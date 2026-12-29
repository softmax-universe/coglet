import Foundation

/// Every built-in plugin tool name, as its plugin declares it. The Computer bridge admits no other.
/// These tools are deliberately *not* in the frozen surface catalog (`apps/softmax-mac/Surface/catalog.v1.*`).
/// See docs/design/softmax-mac-plugins.md ("Agent tools").
public enum AgentToolName {
    public static let all: [String] = DisplayTools.toolNames + [AppLauncherCore.launchTool, ScreenSharingCore.connectTool]
                calendar: CalendarCore, volume: VolumeControlling, batteryDisk: BatteryDiskReading, clipboard: ClipboardWriting, files: FileSearching, appleScript: AppleScriptControlling? = nil,
