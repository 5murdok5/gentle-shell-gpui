//! The messages queued behind a running agent turn, as Pi's `queue_update`
//! lists them (`steering` and `followUp`, each the complete current queue),
//! and editing one of them. Pi has no per-message dequeue: editing takes the
//! whole queue out with `clear_queue` and sends back the ones not edited.

use serde_json::Value;

/// Which of Pi's two queues a message waits in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueKind {
    /// Delivered to the running turn between its steps (`steer`).
    Steering,
    /// Delivered once the agent has nothing else to do (`follow_up`).
    FollowUp,
}

impl QueueKind {
    /// The field Pi lists this queue under.
    fn key(self) -> &'static str {
        match self {
            QueueKind::Steering => "steering",
            QueueKind::FollowUp => "followUp",
        }
    }
}

/// One queued message: its queue and its text (Pi lists texts only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedMessage {
    pub kind: QueueKind,
    pub text: String,
}

/// The queue in delivery order, steering first, then follow-ups, from a
/// `queue_update` event or a `clear_queue` answer (the same two fields).
pub fn parse(value: &Value) -> Vec<QueuedMessage> {
    [QueueKind::Steering, QueueKind::FollowUp]
        .into_iter()
        .flat_map(|kind| {
            value[kind.key()]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(move |text| QueuedMessage {
                    kind,
                    text: text.to_string(),
                })
        })
        .collect()
}

/// A message's text on one line, for a row: whitespace and line breaks
/// collapse into single spaces.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The message picked to edit: its queue, its place in that queue and that
/// queue's texts as shown, to find it again among what `clear_queue`
/// returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditTarget {
    kind: QueueKind,
    index: usize,
    shown: Vec<String>,
}

impl EditTarget {
    /// The message at `position` of `queue` (as [`parse`] orders it).
    pub fn at(queue: &[QueuedMessage], position: usize) -> Option<Self> {
        let picked = queue.get(position)?;
        let index = queue[..position]
            .iter()
            .filter(|message| message.kind == picked.kind)
            .count();
        let shown = queue
            .iter()
            .filter(|message| message.kind == picked.kind)
            .map(|message| message.text.clone())
            .collect();
        Some(Self {
            kind: picked.kind,
            index,
            shown,
        })
    }
}

/// What to do with the messages `clear_queue` took out to edit one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueueEdit {
    /// Texts for the composer, the edited one first, unsent.
    pub composer: Vec<String>,
    /// Messages to queue again, in their order and queue.
    pub requeue: Vec<QueuedMessage>,
    /// The edited message was still queued (not delivered meanwhile).
    pub found: bool,
}

/// Split what `clear_queue` returned when editing `target`. While the turn
/// still `running`, the edited message goes to the composer and the others
/// are queued again; one no longer there (delivered meanwhile) is not
/// invented, and everything returned is queued again. Once the turn has
/// ended nothing is sent unasked: every returned text goes to the composer,
/// the edited one first.
pub fn split_for_edit(returned: &[QueuedMessage], target: &EditTarget, running: bool) -> QueueEdit {
    // Pi delivers from the front of each queue and queues new ones at its
    // end: what returns of the picked queue is the shown one less its first
    // `delivered`, then anything queued since. The fewest that fit (all of
    // them always do) tell whether the picked message is still there, and
    // where; an equal text left behind is not taken for it.
    let same_kind: Vec<usize> = returned
        .iter()
        .enumerate()
        .filter(|(_, message)| message.kind == target.kind)
        .map(|(position, _)| position)
        .collect();
    let delivered = (0..=target.shown.len())
        .find(|&delivered| {
            let left = &target.shown[delivered..];
            left.len() <= same_kind.len()
                && left
                    .iter()
                    .zip(&same_kind)
                    .all(|(text, &position)| returned[position].text == *text)
        })
        .unwrap_or(target.shown.len());
    let position = target
        .index
        .checked_sub(delivered)
        .and_then(|index| same_kind.get(index).copied());
    let edited = position.map(|position| returned[position].text.clone());
    let others = returned
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != position)
        .map(|(_, message)| message.clone());
    if running {
        QueueEdit {
            composer: edited.into_iter().collect(),
            requeue: others.collect(),
            found: position.is_some(),
        }
    } else {
        QueueEdit {
            composer: edited
                .into_iter()
                .chain(others.map(|message| message.text))
                .collect(),
            requeue: Vec::new(),
            found: position.is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    /// Pi delivers from the front of each queue: an earlier message
    /// delivered meanwhile moves the picked one up, it isn't gone.
    #[test]
    fn an_earlier_delivery_still_finds_the_picked_message() {
        let queue = [steer("a"), steer("b"), follow("c")];
        let target = EditTarget::at(&queue, 1).unwrap();
        assert_eq!(
            split_for_edit(&[steer("b"), follow("c")], &target, true),
            QueueEdit {
                composer: vec!["b".into()],
                requeue: vec![follow("c")],
                found: true,
            }
        );
        let target = EditTarget::at(&[follow("f1"), follow("f2")], 1).unwrap();
        let edit = split_for_edit(&[follow("f2")], &target, true);
        assert!(edit.found, "{edit:?}");
        assert_eq!(edit.composer, vec!["f2".to_string()]);
        // Two equal texts: the later one is the picked one.
        let target = EditTarget::at(&[steer("x"), steer("x")], 1).unwrap();
        assert_eq!(
            split_for_edit(&[steer("x"), steer("x")], &target, true),
            QueueEdit {
                composer: vec!["x".into()],
                requeue: vec![steer("x")],
                found: true,
            }
        );
    }

    /// An equal text left behind is not the picked message: Pi delivers from
    /// the front, so with `[x, x]` the first one delivered leaves the second.
    #[test]
    fn a_delivered_message_is_not_taken_for_an_equal_one_left() {
        let target = EditTarget::at(&[steer("x"), steer("x")], 0).unwrap();
        assert_eq!(
            split_for_edit(&[steer("x")], &target, true),
            QueueEdit {
                composer: Vec::new(),
                requeue: vec![steer("x")],
                found: false,
            }
        );
        // Nothing delivered: the first one is the picked one.
        assert_eq!(
            split_for_edit(&[steer("x"), steer("x")], &target, true),
            QueueEdit {
                composer: vec!["x".into()],
                requeue: vec![steer("x")],
                found: true,
            }
        );
        // One delivered ahead of the picked one: it moved up one place.
        let target = EditTarget::at(&[follow("x"), follow("x"), follow("x")], 1).unwrap();
        let edit = split_for_edit(&[follow("x"), follow("x")], &target, true);
        assert_eq!(edit.composer, vec!["x".to_string()]);
        assert_eq!(edit.requeue, vec![follow("x")]);
        assert!(edit.found, "{edit:?}");
    }

    /// A message queued after the click is queued again, not edited.
    #[test]
    fn a_message_queued_meanwhile_is_queued_again() {
        let target = EditTarget::at(&[steer("a")], 0).unwrap();
        assert_eq!(
            split_for_edit(&[steer("a"), steer("x")], &target, true),
            QueueEdit {
                composer: vec!["a".into()],
                requeue: vec![steer("x")],
                found: true,
            }
        );
    }

    use super::*;
    use serde_json::json;

    fn steer(text: &str) -> QueuedMessage {
        QueuedMessage {
            kind: QueueKind::Steering,
            text: text.into(),
        }
    }

    fn follow(text: &str) -> QueuedMessage {
        QueuedMessage {
            kind: QueueKind::FollowUp,
            text: text.into(),
        }
    }

    #[test]
    fn the_queue_lists_steering_first_then_follow_ups_in_order() {
        let event = json!({"type": "queue_update", "steering": ["a", "b"], "followUp": ["c"]});
        assert_eq!(parse(&event), [steer("a"), steer("b"), follow("c")]);
        assert_eq!(parse(&json!({"type": "queue_update"})), []);
        // Anything but a text is not a message.
        assert_eq!(
            parse(&json!({"steering": [1, "a", null], "followUp": "c"})),
            [steer("a")]
        );
    }

    #[test]
    fn a_row_shows_the_message_on_one_line() {
        assert_eq!(one_line("  fix the\n\ntests  now "), "fix the tests now");
    }

    #[test]
    fn a_target_counts_its_place_within_its_own_queue() {
        let queue = [steer("a"), steer("b"), follow("b")];
        let target = EditTarget::at(&queue, 2).unwrap();
        assert_eq!(
            target,
            EditTarget {
                kind: QueueKind::FollowUp,
                index: 0,
                shown: vec!["b".into()]
            }
        );
        assert_eq!(EditTarget::at(&queue, 3), None);
    }

    #[test]
    fn editing_while_running_takes_the_message_and_requeues_the_rest() {
        let queue = [steer("a"), steer("b"), follow("c")];
        let target = EditTarget::at(&queue, 1).unwrap();
        assert_eq!(
            split_for_edit(&queue, &target, true),
            QueueEdit {
                composer: vec!["b".into()],
                requeue: vec![steer("a"), follow("c")],
                found: true,
            }
        );
    }

    #[test]
    fn a_message_delivered_meanwhile_is_not_invented() {
        // The picked message itself was delivered: everything returned is
        // queued again.
        let target = EditTarget::at(&[steer("a"), steer("b")], 0).unwrap();
        assert_eq!(
            split_for_edit(&[steer("b")], &target, true),
            QueueEdit {
                composer: Vec::new(),
                requeue: vec![steer("b")],
                found: false,
            }
        );
        // The same text in the other queue is another message.
        let target = EditTarget::at(&[steer("c")], 0).unwrap();
        assert_eq!(
            split_for_edit(&[follow("c")], &target, true),
            QueueEdit {
                composer: Vec::new(),
                requeue: vec![follow("c")],
                found: false,
            }
        );
        // An empty answer: nothing to do.
        assert_eq!(split_for_edit(&[], &target, true), QueueEdit::default());
    }

    #[test]
    fn once_the_turn_ended_everything_goes_to_the_composer_edited_first() {
        let queue = [steer("a"), steer("b"), follow("c")];
        let target = EditTarget::at(&queue, 1).unwrap();
        assert_eq!(
            split_for_edit(&queue, &target, false),
            QueueEdit {
                composer: vec!["b".into(), "a".into(), "c".into()],
                requeue: Vec::new(),
                found: true,
            }
        );
        let returned = [follow("c")];
        assert_eq!(
            split_for_edit(&returned, &target, false),
            QueueEdit {
                composer: vec!["c".into()],
                requeue: Vec::new(),
                found: false,
            }
        );
    }
}
