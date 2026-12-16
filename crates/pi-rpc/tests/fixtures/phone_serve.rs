#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetConsoleWindow() -> *mut std::ffi::c_void;
}

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    assert!(args == ["serve", "status", "--json"] || args == ["status", "--json", "--peers=false"]);
    // SAFETY: GetConsoleWindow takes no arguments and only queries this process.
    let no_console = unsafe { GetConsoleWindow().is_null() };
    println!("{}|{}", std::env::current_dir().unwrap().display(), no_console);
}
