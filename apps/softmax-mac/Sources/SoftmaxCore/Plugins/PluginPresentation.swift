/// How Settings shows a built-in plugin on one line. The descriptor's summary keeps every fact
/// and is shown under Privacy and access.
public struct PluginPresentation: Equatable, Sendable {
    public let title: String
    public let line: String
    /// An SF Symbol name.
    public let symbol: String

    public init(_ descriptor: PluginDescriptor) {
        let known = Self.known.first { $0.id == descriptor.id }
        title = known?.title ?? descriptor.name
        line = known?.line ?? descriptor.summary
        symbol = known?.symbol ?? "puzzlepiece.extension"
    }

    /// Where a plugin of this Mac stands in its group. Unknown ones go last.
    public static func order(_ id: String) -> Int { known.firstIndex { $0.id == id } ?? known.count }

    private static let known: [(id: String, title: String, line: String, symbol: String)] = [
        (WebTools.pluginID, "Web & Media Search", "Search public pages, pictures and videos.", "globe"),
        (MusicControlCore.pluginID, "Music", "Play and pause Spotify and Apple Music.", "music.note"),
        (RemindersCore.pluginID, "Reminders", "Timers and reminders from Babybear.", "checklist"),
        (CalendarCore.pluginID, "Mac calendar", "Ask what’s next.", "calendar"),
        (AppLauncherCore.pluginID, "Open apps", "Say “open Safari” to start an app.", "square.grid.2x2"),
        (SystemVolumeCore.pluginID, "Volume and quitting apps", "Volume, battery, disk space, quitting apps.", "speaker.wave.2"),
        (WindowArrangeCore.pluginID, "Windows", "Halves, fill or centre the front window.", "macwindow.on.rectangle"),
        (ScreenSharingCore.pluginID, "Screen Sharing", "Connect to saved computers by voice.", "display"),
        (AppleScriptTools.pluginID, "Notes, Finder and Mail", "Notes, selected files, unread mail.", "doc.text"),
        (ClipboardCore.pluginID, "Clipboard", "Copy text when you ask.", "doc.on.clipboard"),
        (ImageGenerationCore.pluginID, "Image generation", "Create and edit pictures with Gemini.", "photo.badge.plus"),
        (FileFindCore.pluginID, "Find files", "Find files by name.", "doc.text.magnifyingglass"),
        (MediaGenerationCore.pluginID, "Video and audio", "Short video, speech and music clips.", "film"),
        (DisplaySurfaceManager.pluginID, "Display surfaces", "Show pictures, pages and tables.", "macwindow"),
        (AccountService.gmail.pluginID, "Gmail", "Search your mail.", "envelope"),
        (AccountService.slack.pluginID, "Slack", "Search your messages.", "number"),
        (AccountService.github.pluginID, "GitHub", "Unread notifications.", "bell"),
        (AccountService.googlecalendar.pluginID, "Google Calendar", "Coming events.", "calendar"),
        (AccountService.googledrive.pluginID, "Google Drive", "Names of your files.", "folder"),
        (AccountService.googledocs.pluginID, "Google Docs", "Read a document.", "doc.text"),
        (AccountService.googlesheets.pluginID, "Google Sheets", "Read a spreadsheet.", "tablecells"),
        (AccountService.googleslides.pluginID, "Google Slides", "Read a presentation.", "play.rectangle"),
        (AccountService.googlecontacts.pluginID, "Google Contacts", "Look up a person.", "person.crop.circle"),
        (AccountService.googletasks.pluginID, "Google Tasks", "Open tasks.", "checkmark.circle")
    ]
}
