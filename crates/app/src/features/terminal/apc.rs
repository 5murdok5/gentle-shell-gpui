//! Keeps Kitty graphics APCs that carry their image inline (`t=d`, or no
//! `t=` at all, whose default is inline) and drops every other APC before
//! the terminal engine parses it. Without this, a program (or another
//! machine's shell, through a relay) can make the engine open a local
//! file: the Kitty protocol's `t=f`, `t=t` and `t=s` media name a path or a
//! shared memory object, and the engine's reply tells the sender whether
//! that path exists.
//!
//! The filter is a state machine over the byte stream, so a sequence split
//! across output records is handled the same as one that arrives whole. A
//! dropped APC is never buffered and a kept one is streamed, so its size
//! costs nothing here. It reads the stream the way the engine does: the
//! bytes the engine passes over are passed over here too, wherever they
//! could hide the start of an APC or one of its keys.

use std::borrow::Cow;
use std::io::{self, Read};

use rio_vt::corcovado::{Poll, PollOpt, Ready, Token};
use rio_vt::teletypewriter::{ChildEvent, EventedPty, ProcessReadWrite, Pty, WinsizeBuilder};

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const ST: u8 = b'\\';
const APC: u8 = b'_';
const KITTY: u8 = b'G';

/// The most read of an APC's control keys: a real one is under a hundred
/// bytes, and one that runs longer is dropped unparsed.
const MAX_CONTROL_BYTES: usize = 4096;

/// The most the engine's loop reads while the filter drops all of it. Past
/// it the read says there was nothing, so the loop gives the terminal up as
/// it does after a burst of output, and reads on when polled again.
const MAX_DISCARDED_PER_READ: usize = 256 * 1024;

/// A byte the engine executes right after an escape, still waiting for what
/// the escape starts. What it does with one doesn't depend on that wait, so
/// the filter may let it through before the wait is over.
fn executed_after_escape(byte: u8) -> bool {
    matches!(byte, 0x00..=0x17 | 0x19 | 0x1c..=0x1f)
}

/// A byte the engine discards inside an APC, as if it weren't written: one
/// could split a key (`t\x01=f`) were it counted here.
fn ignored_inside_apc(byte: u8) -> bool {
    matches!(byte, 0x00..=0x06 | 0x08..=0x17 | 0x19 | 0x1c..=0x1f)
}

/// Where the filter is in the stream.
#[derive(Debug, Default, PartialEq, Eq)]
enum State {
    /// Outside any escape or APC.
    #[default]
    Text,
    /// Right after an escape, waiting for what it starts: the engine also
    /// waits past control bytes, DEL and anything above ASCII, and past
    /// further escapes.
    Escape,
    /// Inside an APC whose keys aren't complete yet.
    Header,
    /// Inside an APC that is passed through.
    Keeping,
    /// Inside an APC that is discarded.
    Dropping,
}

/// Whether Kitty control keys carry their image inline: every `t=` says
/// `d`, and none says `f`, `t` or `s`. Without a `t=` the medium is inline,
/// the protocol's default.
fn keeps_inline_only(control: &[u8]) -> bool {
    control
        .split(|&b| b == b',')
        .filter_map(|key| {
            key.iter()
                .position(|&b| b == b'=')
                .map(|at| (&key[..at], &key[at + 1..]))
        })
        .all(|(key, value)| key != b"t" || value == b"d")
}

/// Whether `header` (an escape, the APC byte, and the keys read so far) is
/// a Kitty APC whose image comes inline.
fn keeps_kitty_inline(header: &[u8]) -> bool {
    header.len() > 2 && header[2] == KITTY && keeps_inline_only(&header[3..])
}

/// Drops APCs that don't carry a Kitty image inline. Feed it every chunk of
/// a terminal's output, in order, and give the engine what `feed` returns.
#[derive(Debug, Default)]
pub(super) struct ApcFilter {
    state: State,
    /// The APC's start and control keys while they are read, so a kept one
    /// is emitted whole once its `t=` is known.
    header: Vec<u8>,
    /// Whether an escape at the end of the last chunk is still to be read
    /// with the next one.
    held: Vec<u8>,
}

impl ApcFilter {
    pub(super) fn new() -> Self {
        Self::default()
    }

    /// Filters one chunk of output. What it returns borrows the chunk when
    /// nothing was removed from it, and is valid until the next call.
    pub(super) fn feed<'a>(&mut self, bytes: &'a [u8]) -> Cow<'a, [u8]> {
        if self.held.is_empty() {
            if self.state == State::Text && !bytes.contains(&ESC) {
                return Cow::Borrowed(bytes);
            }
            return Cow::Owned(self.run(bytes));
        }
        let mut held = std::mem::take(&mut self.held);
        held.extend_from_slice(bytes);
        Cow::Owned(self.run(&held))
    }

    /// The most the filter puts in front of a chunk's own output: what it
    /// held back, and a kept APC's keys, read from earlier chunks.
    fn pending(&self) -> usize {
        self.held.len() + self.header.len()
    }

    /// The state machine over a whole chunk.
    fn run(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(chunk.len());
        let mut rest = chunk;
        loop {
            match self.state {
                State::Text => {
                    let Some(at) = rest.iter().position(|&b| b == ESC) else {
                        out.extend_from_slice(rest);
                        return out;
                    };
                    out.extend_from_slice(&rest[..at]);
                    rest = &rest[at + 1..];
                    self.state = State::Escape;
                }
                State::Escape => {
                    loop {
                        match rest.first() {
                            // What the escape starts is read with the next chunk.
                            None => {
                                self.held.push(ESC);
                                return out;
                            }
                            // The engine executes it there as anywhere else.
                            Some(&byte) if executed_after_escape(byte) => {
                                out.push(byte);
                                rest = &rest[1..];
                            }
                            // Another escape, DEL or a byte above ASCII keeps
                            // the engine waiting: dropped here as it is there.
                            Some(&ESC | 0x7f | 0x80..=0xff) => {
                                rest = &rest[1..];
                            }
                            Some(&APC) => {
                                self.state = State::Header;
                                self.header = vec![ESC, APC];
                                rest = &rest[1..];
                                break;
                            }
                            Some(&byte) => {
                                out.push(ESC);
                                out.push(byte);
                                self.state = State::Text;
                                rest = &rest[1..];
                                break;
                            }
                        }
                    }
                }
                State::Header | State::Keeping | State::Dropping => {
                    let Some(at) = rest
                        .iter()
                        .position(|&b| matches!(b, ESC | BEL | CAN | SUB))
                    else {
                        self.absorb(&mut out, rest);
                        return out;
                    };
                    self.absorb(&mut out, &rest[..at]);
                    match rest[at] {
                        BEL => {
                            self.finish(&mut out, &[BEL]);
                            rest = &rest[at + 1..];
                        }
                        // These end the APC without terminating it: what was
                        // kept stays unfinished, as it does for the engine.
                        CAN | SUB => {
                            self.finish(&mut out, &[]);
                            out.push(rest[at]);
                            rest = &rest[at + 1..];
                        }
                        _ => match rest.get(at + 1) {
                            // The APC's terminator, swallowed with its escape.
                            Some(&ST) => {
                                self.finish(&mut out, &[ESC, ST]);
                                rest = &rest[at + 2..];
                            }
                            // Whether it terminated the APC is read with the
                            // next chunk.
                            None => {
                                self.held.push(ESC);
                                return out;
                            }
                            // Another escape ends the APC, and the sequence
                            // it starts is the stream's again.
                            Some(_) => {
                                self.finish(&mut out, &[]);
                                rest = &rest[at..];
                            }
                        },
                    }
                }
            }
        }
    }

    /// Takes the APC's bytes that don't end it.
    fn absorb(&mut self, out: &mut Vec<u8>, bytes: &[u8]) {
        match self.state {
            State::Keeping => out.extend_from_slice(bytes),
            State::Dropping => {}
            State::Header => {
                for (at, &byte) in bytes.iter().enumerate() {
                    if ignored_inside_apc(byte) {
                        continue;
                    }
                    let first = self.header.len() == 2;
                    // The first byte names the protocol: only Kitty's is kept.
                    if (first && byte != KITTY)
                        || (byte != b';' && self.header.len() >= MAX_CONTROL_BYTES)
                    {
                        self.discard();
                        return;
                    }
                    if byte == b';' {
                        if keeps_kitty_inline(&self.header) {
                            self.state = State::Keeping;
                            out.append(&mut self.header);
                            out.push(b';');
                            out.extend_from_slice(&bytes[at + 1..]);
                        } else {
                            self.discard();
                        }
                        return;
                    }
                    self.header.push(byte);
                }
            }
            State::Text | State::Escape => unreachable!("not inside an APC"),
        }
    }

    /// Ends the APC, emitting `terminator` when it was kept.
    fn finish(&mut self, out: &mut Vec<u8>, terminator: &[u8]) {
        let kept = match self.state {
            State::Keeping => true,
            State::Header => keeps_kitty_inline(&self.header),
            State::Dropping | State::Text | State::Escape => false,
        };
        if kept {
            if self.state == State::Header {
                out.append(&mut self.header);
            }
            out.extend_from_slice(terminator);
        }
        self.state = State::Text;
        self.header = Vec::new();
    }

    fn discard(&mut self) {
        self.state = State::Dropping;
        self.header = Vec::new();
    }
}

/// A local PTY whose output reaches the engine's I/O loop through the
/// filter. The engine owns that loop and reads the PTY on its own thread,
/// so the PTY is wrapped instead of the loop; everything but the reading
/// is passed on to the PTY as it was.
pub(super) struct FilteredPty {
    pty: Pty,
    filter: ApcFilter,
}

impl FilteredPty {
    pub(super) fn new(pty: Pty) -> Self {
        Self {
            pty,
            filter: ApcFilter::new(),
        }
    }
}

impl io::Read for FilteredPty {
    /// Reads the PTY into `buf` and gives what the filter keeps of it. A
    /// read that the filter empties is followed by another, so `Ok(0)` and
    /// errors (a closed PTY, or nothing to read yet) are always the PTY's
    /// own.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        read_filtered(self.pty.reader(), &mut self.filter, buf)
    }
}

impl ProcessReadWrite for FilteredPty {
    type Reader = Self;
    type Writer = <Pty as ProcessReadWrite>::Writer;

    fn reader(&mut self) -> &mut Self::Reader {
        self
    }

    fn read_token(&self) -> Token {
        self.pty.read_token()
    }

    fn writer(&mut self) -> &mut Self::Writer {
        self.pty.writer()
    }

    fn write_token(&self) -> Token {
        self.pty.write_token()
    }

    fn set_winsize(&mut self, size: WinsizeBuilder) -> Result<(), io::Error> {
        self.pty.set_winsize(size)
    }

    fn register(
        &mut self,
        poll: &Poll,
        token: &mut dyn Iterator<Item = Token>,
        interest: Ready,
        poll_opts: PollOpt,
    ) -> io::Result<()> {
        self.pty.register(poll, token, interest, poll_opts)
    }

    fn reregister(&mut self, poll: &Poll, interest: Ready, poll_opts: PollOpt) -> io::Result<()> {
        self.pty.reregister(poll, interest, poll_opts)
    }

    fn deregister(&mut self, poll: &Poll) -> io::Result<()> {
        self.pty.deregister(poll)
    }
}

impl EventedPty for FilteredPty {
    /// Ends the shell the way the PTY's own shutdown does.
    fn shutdown(&mut self) -> io::Result<()> {
        self.pty.shutdown()
    }

    fn child_event_token(&self) -> Token {
        self.pty.child_event_token()
    }

    fn next_child_event(&mut self) -> Option<ChildEvent> {
        self.pty.next_child_event()
    }
}

/// Reads `reader` through `filter` into `buf`: what the filter keeps of
/// the bytes read, of which `Ok(0)` and errors are the reader's own. A read
/// whose bytes the filter drops whole is followed by another, up to
/// [`MAX_DISCARDED_PER_READ`] bytes; then this says there was nothing to
/// read, as a PTY with an empty queue would.
fn read_filtered(
    reader: &mut impl Read,
    filter: &mut ApcFilter,
    buf: &mut [u8],
) -> io::Result<usize> {
    let mut consumed = 0;
    loop {
        // Room for what the filter puts in front from earlier reads.
        let Some(room) = buf
            .len()
            .checked_sub(filter.pending())
            .filter(|room| *room > 0)
        else {
            return Err(io::ErrorKind::WouldBlock.into());
        };
        let got = reader.read(&mut buf[..room])?;
        if got == 0 {
            return Ok(0);
        }
        consumed += got;
        let kept = match filter.feed(&buf[..got]) {
            Cow::Borrowed(_) => return Ok(got),
            Cow::Owned(kept) => kept,
        };
        if !kept.is_empty() {
            // What was kept is what was read and what was held back from
            // earlier reads, which is why room was left for it.
            buf[..kept.len()].copy_from_slice(&kept);
            return Ok(kept.len());
        }
        if consumed >= MAX_DISCARDED_PER_READ {
            return Err(io::ErrorKind::WouldBlock.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use rio_vt::performer::parser::{Params, Parser, Perform};

    use super::*;

    fn kitty(control: &str, payload: &str) -> String {
        format!("\x1b_G{control};{payload}\x1b\\")
    }

    #[test]
    fn text_without_an_apc_passes_unchanged() {
        let mut filter = ApcFilter::new();
        assert!(matches!(filter.feed(b"hello red"), Cow::Borrowed(_)));
        assert_eq!(
            filter.feed(b"hello \x1b[31mred"),
            b"hello \x1b[31mred".as_slice()
        );
    }

    #[test]
    fn apcs_that_name_a_file_or_memory_are_dropped() {
        for control in ["a=t,t=f,f=32,s=1,v=1", "t=t", "t=s", "a=t,t=f,t=d"] {
            let mut filter = ApcFilter::new();
            let apc = format!("\x1b_G{control};/etc/passwd\x07");
            assert_eq!(filter.feed(apc.as_bytes()), b"".as_slice(), "{control}");
            assert_eq!(filter.feed(b"after"), b"after".as_slice());
        }
    }

    #[test]
    fn an_inline_image_passes_whole_with_its_terminator() {
        let mut filter = ApcFilter::new();
        let apc = kitty("a=T,f=32,s=1,v=1,t=d", "AAAA");
        assert_eq!(filter.feed(apc.as_bytes()), apc.as_bytes());
        let bel = "\x1b_Ga=t,t=d,i=31,d=I\x07".to_string();
        assert_eq!(filter.feed(bel.as_bytes()), bel.as_bytes());
    }

    #[test]
    fn an_inline_image_passes_however_its_keys_are_written() {
        for control in ["t=d,a=T,i=31,f=32", "a=T,i=31,f=32,s=1,v=1", "a=t,t=d,t=d"] {
            let mut filter = ApcFilter::new();
            let apc = kitty(control, "AAAA");
            assert_eq!(filter.feed(apc.as_bytes()), apc.as_bytes(), "{control}");
        }
    }

    #[test]
    fn a_key_hidden_behind_a_control_byte_counts_as_written() {
        // The engine drops the control bytes it ignores inside an APC
        // before splitting the keys, and the last `t=` wins. A kept APC's
        // keys lose them here as they would there; its data keeps them.
        for (apc, expected) in [
            (kitty("a=t,t=d,t\x01=f", "/etc/passwd"), "".to_string()),
            (kitty("a=t,t=d,\x1ft=f", "/etc/passwd"), "".to_string()),
            (
                kitty("a=t,t=d;\x01t=f", "/etc/passwd"),
                kitty("a=t,t=d;\x01t=f", "/etc/passwd"),
            ),
            (
                kitty("a=t,t\x01=d,f=32", "AAAA"),
                kitty("a=t,t=d,f=32", "AAAA"),
            ),
            (
                kitty("a=t,t=d\x01,f=32", "AAAA"),
                kitty("a=t,t=d,f=32", "AAAA"),
            ),
        ] {
            let mut filter = ApcFilter::new();
            assert_eq!(filter.feed(apc.as_bytes()), expected.as_bytes(), "{apc:?}");
        }
    }

    #[test]
    fn an_apc_started_behind_what_the_engine_passes_over_is_dropped() {
        // The engine executes the control bytes and passes over the rest.
        for (stream, out) in [
            (
                &b"a\x1b\x07\x01_Gi=1,a=t,t=f;/x\x1b\\b"[..],
                &b"a\x07\x01b"[..],
            ),
            (&b"a\x1b\x1b\x1b_Gi=1,a=t,t=f;/x\x1b\\b"[..], &b"ab"[..]),
            (&b"a\x1b\x7f\x80_Gi=1,a=t,t=f;/x\x1b\\b"[..], &b"ab"[..]),
        ] {
            let mut filter = ApcFilter::new();
            assert_eq!(filter.feed(stream), out, "{stream:?}");
        }
        // What follows such an escape otherwise is the stream's own.
        let mut filter = ApcFilter::new();
        assert_eq!(
            filter.feed(b"\x1b\x07\x07[31m"),
            b"\x07\x07\x1b[31m".as_slice()
        );
        let mut filter = ApcFilter::new();
        assert_eq!(filter.feed(b"\x1b\x18b"), b"\x1b\x18b".as_slice());
    }

    #[test]
    fn other_apcs_are_dropped() {
        let mut filter = ApcFilter::new();
        assert_eq!(filter.feed(b"\x1b_foo\x1b\\x"), b"x".as_slice());
    }

    #[test]
    fn a_sequence_split_across_chunks_is_filtered_like_a_whole_one() {
        let dropped = format!("a{}b", kitty("a=t,t=f,f=32", "/tmp/x"));
        let kept = kitty("t=d,f=32", "AAAA");
        let inline = format!("a\x1b\x01{kept}b");
        for (apc, expected) in [
            (dropped.as_str(), "ab".to_string()),
            (inline.as_str(), format!("a\x01{kept}b")),
        ] {
            for split in 1..apc.len() {
                let mut filter = ApcFilter::new();
                let (head, tail) = apc.as_bytes().split_at(split);
                let out = [
                    filter.feed(head).into_owned(),
                    filter.feed(tail).into_owned(),
                ]
                .concat();
                assert_eq!(out, expected.as_bytes(), "split at {split}");
            }
        }
    }

    #[test]
    fn an_escape_that_ends_the_chunk_alone_is_kept_for_the_next() {
        let mut filter = ApcFilter::new();
        assert_eq!(filter.feed(b"hi\x1b"), b"hi".as_slice());
        assert_eq!(filter.feed(b"[2J"), b"\x1b[2J".as_slice());
        assert_eq!(filter.state, State::Text);
        assert!(filter.held.is_empty());
        assert_eq!(filter.feed(b"\x1b\x01"), b"\x01".as_slice());
        assert_eq!(filter.feed(b"_Ga=t,t=f;/x\x1b\\x"), b"x".as_slice());
    }

    #[test]
    fn can_or_sub_ends_the_apc_as_it_does_for_the_engine() {
        for byte in [CAN, SUB] {
            let mut filter = ApcFilter::new();
            let stream = [b"\x1b_Ga=t,t=f;/x".as_slice(), &[byte], b"after"].concat();
            let expected: Vec<u8> = [[byte].as_slice(), b"after".as_slice()].concat();
            assert_eq!(filter.feed(&stream), expected.as_slice());
            assert_eq!(filter.state, State::Text);
        }
        // One that was kept stays unfinished, as the engine leaves it.
        let mut filter = ApcFilter::new();
        let stream = [b"\x1b_Ga=t,t=d;AAAA".as_slice(), &[CAN], b"after"].concat();
        assert_eq!(
            filter.feed(&stream),
            b"\x1b_Ga=t,t=d;AAAA\x18after".as_slice()
        );
    }

    #[test]
    fn an_unterminated_apc_is_dropped_and_holds_nothing_back() {
        let mut filter = ApcFilter::new();
        assert_eq!(filter.feed(b"\x1b_Gt=f,f=100;/etc"), b"".as_slice());
        assert_eq!(filter.feed(&[b'a'; 10_000]), b"".as_slice());
        assert!(filter.header.is_empty());
        assert_eq!(filter.state, State::Dropping);
        assert_eq!(filter.pending(), 0);
    }

    #[test]
    fn control_keys_longer_than_any_real_ones_are_dropped() {
        let mut filter = ApcFilter::new();
        let mut bytes = b"\x1b_G".to_vec();
        bytes.extend(std::iter::repeat_n(b'k', MAX_CONTROL_BYTES + 1));
        bytes.extend_from_slice(b";AAAA\x1b\\x");
        assert_eq!(filter.feed(&bytes), b"x".as_slice());
    }

    /// Reads its chunks in order, then says there is nothing to read.
    struct Chunks<'a>(Vec<&'a [u8]>);

    impl Read for Chunks<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let Some(next) = self.0.first_mut() else {
                return Err(io::ErrorKind::WouldBlock.into());
            };
            let got = next.len().min(buf.len());
            buf[..got].copy_from_slice(&(*next)[..got]);
            *next = &next[got..];
            if next.is_empty() {
                self.0.remove(0);
            }
            Ok(got)
        }
    }

    /// A held escape is extra output on top of the next read, so a read
    /// that fills `buf` leaves room for it.
    #[test]
    fn a_held_escape_never_overflows_a_full_read() {
        let mut filter = ApcFilter::new();
        let mut buf = [0u8; 16];
        let mut reader = Chunks(vec![
            b"0123456789abcd\x1b",
            b"[31mred\x1b[0m bl\x1b[0m black",
        ]);
        // The last byte is an escape the filter holds back, so the next
        // read leaves room for it and comes one byte short.
        assert_eq!(
            read_filtered(&mut reader, &mut filter, &mut buf).unwrap(),
            14
        );
        assert_eq!(
            read_filtered(&mut reader, &mut filter, &mut buf).unwrap(),
            15
        );
        assert_eq!(&buf[..15], b"\x1b[31mred\x1b[0m bl");
        assert_eq!(
            read_filtered(&mut reader, &mut filter, &mut buf).unwrap(),
            10
        );
        assert_eq!(&buf[..10], b"\x1b[0m black");
    }

    /// A kept image's keys, read with an earlier read, are extra output on
    /// top of a read that fills `buf`.
    #[test]
    fn keys_read_earlier_never_overflow_a_full_read() {
        let mut filter = ApcFilter::new();
        let mut buf = [0u8; 12];
        let mut reader = Chunks(vec![b"\x1b_Ga=t,t=d", b";AAAA"]);
        assert_eq!(
            read_filtered(&mut reader, &mut filter, &mut buf).unwrap(),
            12
        );
        assert_eq!(&buf[..12], b"\x1b_Ga=t,t=d;A");
        assert_eq!(
            read_filtered(&mut reader, &mut filter, &mut buf).unwrap(),
            3
        );
        assert_eq!(&buf[..3], b"AAA");
    }

    #[test]
    fn a_stream_of_dropped_output_does_not_hold_the_read() {
        struct Dropped;
        impl Read for Dropped {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                buf.fill(b'A');
                Ok(buf.len())
            }
        }
        let mut filter = ApcFilter::new();
        assert_eq!(filter.feed(b"\x1b_Gt=f;AAAA"), b"".as_slice());
        let mut buf = [0u8; MAX_DISCARDED_PER_READ];
        assert!(matches!(
            read_filtered(&mut Dropped, &mut filter, &mut buf),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock
        ));
        assert_eq!(filter.state, State::Dropping);
    }

    /// What the engine's parser is told, in order: each character printed
    /// and control executed, and each APC it reads as one entry.
    #[derive(Default)]
    struct Engine {
        actions: Vec<String>,
        apc: Option<Vec<u8>>,
    }

    impl Perform for Engine {
        fn print(&mut self, c: char) {
            self.actions.push(format!("print {c}"));
        }

        fn execute(&mut self, byte: u8) {
            self.actions.push(format!("execute {byte:02x}"));
        }

        fn esc_dispatch(&mut self, intermediates: &[u8], _: bool, byte: u8) {
            self.actions
                .push(format!("esc {intermediates:?} {}", byte as char));
        }

        fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _: bool, action: char) {
            self.actions
                .push(format!("csi {params:?} {intermediates:?} {action}"));
        }

        fn hook(&mut self, params: &Params, intermediates: &[u8], _: bool, action: char) {
            self.actions
                .push(format!("hook {params:?} {intermediates:?} {action}"));
        }

        fn put(&mut self, byte: u8) {
            self.actions.push(format!("put {byte:02x}"));
        }

        fn osc_dispatch(&mut self, params: &[&[u8]], bell: bool) {
            self.actions.push(format!("osc {params:?} {bell}"));
        }

        fn apc_start(&mut self) {
            self.apc = Some(Vec::new());
        }

        fn apc_put(&mut self, byte: u8) {
            self.apc.as_mut().unwrap().push(byte);
        }

        fn apc_end(&mut self) {
            let bytes = self.apc.take().unwrap();
            self.actions
                .push(format!("apc {}", String::from_utf8_lossy(&bytes)));
        }
    }

    /// What the filter hands the engine when `bytes` is cut at every
    /// point (and not cut), as what the engine's parser is told, in order.
    fn filtered_actions(bytes: &[u8]) -> Vec<Vec<String>> {
        let mut all = Vec::new();
        for split in 0..=bytes.len() {
            let mut parser = Parser::default();
            let mut engine = Engine::default();
            let mut filter = ApcFilter::new();
            parser.advance(&mut engine, &filter.feed(&bytes[..split]));
            parser.advance(&mut engine, &filter.feed(&bytes[split..]));
            all.push(engine.actions);
        }
        all
    }

    /// Outside Kitty APCs the filter keeps the control bytes in the order
    /// the engine would read them: around an escape, and around the start
    /// and the end of an APC, what the engine is told is what the stream
    /// without the filter tells it, the dropped APC and its terminator
    /// aside.
    #[test]
    fn control_bytes_outside_apcs_keep_their_order() {
        let file_apc = kitty("a=t,t=f,f=32", "/etc/passwd");
        for stream in [
            format!("a\x07\x1b\x0a{}\r\x1b[31m b", kitty("a=t,t=d", "AAAA")),
            format!("\x1b\x7f\u{80}{file_apc}\x1b\r[31m y"),
            format!(
                "\x1b]0;t\x07\x1b\x18{}\x1b\x0a[2J z",
                kitty("a=t,t=d", "AA")
            ),
        ] {
            let (mut parser, mut engine) = (Parser::default(), Engine::default());
            parser.advance(&mut engine, stream.as_bytes());
            let mut expected = engine.actions;
            let mut drops_terminator = false;
            expected.retain(|action| {
                if drops_terminator {
                    drops_terminator = false;
                    return action != "esc [] \\";
                }
                drops_terminator = action.starts_with("apc ") && action.contains("t=f");
                !drops_terminator
            });
            for (split, actions) in filtered_actions(stream.as_bytes()).into_iter().enumerate() {
                assert_eq!(actions, expected, "{stream:?}, cut at {split}");
            }
        }
    }
    #[test]
    fn filtered_pty_is_send_without_unsafe() {
        fn assert_send<T: Send>() {}
        assert_send::<FilteredPty>();
    }
}
