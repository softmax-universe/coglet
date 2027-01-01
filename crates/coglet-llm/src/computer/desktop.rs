//! Desktop computer-use capability classification and loop budgets.

/// Model rounds and tool calls for an extended desktop computer-use turn.
pub const ROUNDS: usize = 32;
pub const CALLS: usize = 48;

pub const CUTOFF_NOTE: &str = "That desktop call was cut off, so nothing was run or written. Send a smaller call or split it into steps; there is more room now.";

/// Capabilities that activate the extended desktop computer-use budget.
pub fn is_desktop_computer_use(cap: &str) -> bool {
    matches!(
        cap,
        "shell.exec"
            | "shell.start"
            | "shell.read"
            | "shell.write"
            | "shell.kill"
            | "applescript.run"
            | "fs.read"
            | "fs.write"
            | "fs.edit"
            | "fs.list"
            | "fs.search"
            | "fs.stat"
            | "fs.move"
            | "screen.capture"
            | "screen.watch_start"
            | "screen.watch_stop"
            | "screen.watch_status"
            | "screen.diff"
            | "macos.ax_tree"
            | "macos.ax_query"
            | "macos.ax_action"
            | "macos.step"
            | "macos.menus"
            | "macos.shortcuts"
            | "macos.notify"
            | "macos.spotlight"
            | "apps.list"
            | "window.list"
            | "window.control"
            | "clipboard.read"
    )
}

/// Computer-use tools that run on the app's concurrent lane and do not head-of-line block
/// browser calls when they time out.
pub fn is_concurrent_tool(cap: &str) -> bool {
    matches!(
        cap,
        "shell.exec"
            | "shell.start"
            | "shell.read"
            | "shell.write"
            | "shell.kill"
            | "applescript.run"
            | "fs.read"
            | "fs.write"
            | "fs.edit"
            | "fs.list"
            | "fs.search"
            | "fs.stat"
            | "fs.move"
            | "screen.capture"
            | "screen.watch_start"
            | "screen.watch_stop"
            | "screen.watch_status"
            | "screen.diff"
            | "macos.ax_tree"
            | "macos.ax_query"
            | "apps.list"
            | "window.list"
            | "clipboard.read"
            | "macos.spotlight"
    )
}

pub fn is_long_arg_tool(cap: &str) -> bool {
    matches!(
        cap,
        "fs.write" | "fs.edit" | "shell.exec" | "applescript.run"
    )
}
