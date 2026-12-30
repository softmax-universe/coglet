import SwiftUI
import ServiceManagement
import SoftmaxCore
import SoftmaxAppSurface

enum SettingsTab: String, CaseIterable, Identifiable {
    case general = "General"
    case voice = "Voice & Shortcuts"
    case permissions = "Permissions"
    case connections = "Connections & Advanced"
    case plugins = "Plugins"

    var id: Self { self }
    var symbol: String {
        switch self {
        case .general: "gearshape"
        case .voice: "waveform"
        case .permissions: "lock.shield"
        case .connections: "network"
        case .plugins: "puzzlepiece.extension"
        }
    }
    var route: String {
        switch self {
        case .general: "general"
        case .voice: "hotkey"
        case .permissions: "privacy"
        case .connections: "connectedapps"
        case .plugins: "plugins"
        }
    }
    var controlID: String {
        switch self {
        case .general: "settings.tab.general"
        case .voice: "settings.tab.voice"
        case .permissions: "settings.tab.permissions"
        case .connections: "settings.tab.connections"
        case .plugins: "settings.tab.plugins"
        }
    }

    init?(route: String) {
        switch route {
        case "general", "updates": self = .general
        case "hotkey", "audio": self = .voice
        case "privacy": self = .permissions
        case "hub", "coglets", "connectedapps": self = .connections
        case "plugins": self = .plugins
        default: return nil
        }
    }

    static func matching(_ query: String) -> [Self] {
        allCases.filter { SearchMatch.matches(query, title: $0.rawValue, keywords: $0.keywords) }
    }

    var keywords: String {
        switch self {
        case .general: "launch at login startup appearance theme system dark light mode dock orb face text size updates version download install release"
        case .voice: "hotkey audio keyboard hold toggle push to talk input output sound volume cues route speech on-device mac openai realtime gemini live google text only"
        case .permissions: "privacy security microphone accessibility input monitoring screen recording consent awareness capture context looking clicks blocked sites"
        case .connections: "hub router pairing account enrollment offline coglets runtime logs grants capabilities connected apps browser chromium chrome edge brave arc vivaldi extension allowed sites automation supervised drive finder window counts display surfaces mcp servers tools developer device identity restart signed browser work session cogent cogora share sharing conversation memory"
        // Plugin names come from the descriptors; the words here are only other ways to ask.
        case .plugins: "plugins extensions adapters external signed launcher spotify enable disable volume timer notes finder mail google spotlight window arrange " + BuiltInPlugins.searchNames
        }
    }
}

struct SettingsView: View {
    @ObservedObject var model: ShellModel
    @AppStorage("appearance") private var appearance = "System"
    @AppStorage("textScale") private var textScale = 1.0
    @State private var query = ""
    @FocusState private var searchFocused: Bool
    @State private var searchAnchor = NativeFieldAnchor()
    @Environment(\.colorScheme) private var scheme
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.softmaxHighContrast) private var forceContrast
    @Environment(\.softmaxTextScale) private var layoutTextScale
    private var accent: Color { scheme == .dark ? SoftmaxDesignTokens.Dark.accent : SoftmaxDesignTokens.Light.accent }
    private var tabs: [SettingsTab] {
        SettingsTab.matching(query)
    }
    #if SOFTMAX_TEST_HOST
    private func capture(_ phase: SettingsArrowCapture.Phase) {
        settingsArrowCapture(phase, selected: model.selectedTab, queryEmpty: query.isEmpty,
                             matchCount: tabs.count, searchFocused: searchFocused)
    }
    #endif
    var body: some View {
        // A Form's ideal document width must not become the window's width.
        // Propose the actual viewport to both panes before measuring any rows.
        GeometryReader { viewport in
            HStack(spacing: 0) {
                VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[layoutTextScale > 1 ? 1 : 2]) {
                    TextField("Filter settings  /", text: $query).focused($searchFocused)
                        .modifier(SoftmaxSearchFieldFrame())
                        .background(NativeFieldProbe(anchor: searchAnchor).accessibilityHidden(true))
                        .coglet(id: "settings.search", registry: model.appControls, window: "settings",
                            route: model.selectedTab.route, role: "text_field", label: "Search settings",
                            verbs: ["type_text"], value: {
                                .map([.init("kind", .text("text")), .init("value", .text(query))])
                            }, focus: { NativeControlFocus.clearOtherWindows(except: searchAnchor.view?.window); searchFocused = true; return true },
                            focused: {
                                NativeControlFocus.isTextFocus(searchFocused, field: searchAnchor.view, in: NativeControlFocus.window(identified: "softmax.settings"))
                            },
                            focusSettles: true,
                            failure: model.appControlFailure, invoke: { args in
                                guard case .map(let fields) = args,
                                      let value = fields.first(where: { $0.key == "value" }), case .text(let text) = value.value else {
                                    throw ControlRegistryFailure.unsupported
                                }
                                query = text
                            })
                        .accessibilityLabel("Search settings").onSubmit {
                            #if SOFTMAX_TEST_HOST
                            capture(.submitEnter)
                            #endif
                            #if SOFTMAX_TEST_HOST
                            defer { capture(.submitExit) }
                            #endif
                            if !tabs.contains(model.selectedTab), let tab = tabs.first { model.selectedTab = tab }
                        }
                        .onKeyPress(.downArrow) {
                            #if SOFTMAX_TEST_HOST
                            capture(.downEnter)
                            #endif
                            #if SOFTMAX_TEST_HOST
                            defer { capture(.downExit) }
                            #endif
                            guard !tabs.isEmpty else { return .handled }
                            let index = tabs.firstIndex(of: model.selectedTab) ?? 0
                            model.selectedTab = tabs[min(index + 1, tabs.count - 1)]
                            return .handled
                        }
                        .onKeyPress(.upArrow) {
                            #if SOFTMAX_TEST_HOST
                            capture(.upEnter)
                            #endif
                            #if SOFTMAX_TEST_HOST
                            defer { capture(.upExit) }
                            #endif
                            guard !tabs.isEmpty else { return .handled }
                            let index = tabs.firstIndex(of: model.selectedTab) ?? 0
                            model.selectedTab = tabs[max(index - 1, 0)]
                            return .handled
                        }
                    ForEach(tabs) { tab in
                        let select = { model.selectedTab = tab }
                        Button(action: select) {
                            HStack(spacing: 8) {
                                Image(systemName: tab.symbol).frame(width: 16).accessibilityHidden(true)
                                highlightedMatch(tab.rawValue, query: query)
                                Spacer(minLength: 0)
                                if tab == .permissions && missingPermissions {
                                    Circle().fill(.orange).frame(width: 6, height: 6)
                                        .accessibilityHidden(true)
                                }
                            }
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(maxWidth: .infinity, alignment: .leading).padding(6)
                                .background(model.selectedTab == tab ? accent.opacity(0.14) : .clear, in: RoundedRectangle(cornerRadius: SoftmaxDesignTokens.radiusControl))
                                .overlay(RoundedRectangle(cornerRadius: SoftmaxDesignTokens.radiusControl)
                                    .strokeBorder(model.selectedTab == tab && (contrast == .increased || forceContrast) ? accent : .clear, lineWidth: 2))
                        }.buttonStyle(.borderless)
                            .fontWeight(model.selectedTab == tab ? .semibold : .regular)
                            .accessibilityLabel(tab.rawValue)
                            .accessibilityHint(tab == .permissions && missingPermissions ? "Missing permissions" : "")
                            .accessibilityAddTraits(model.selectedTab == tab ? .isSelected : [])
                            // The sidebar is visible on every route, so it registers under the actual open route.
                            .coglet(id: tab.controlID, registry: model.appControls,
                                window: "settings", route: model.selectedTab.route, role: "tab",
                                label: tab.rawValue, verbs: ["press"], value: { .map([.init("kind", .text("none"))]) },
                                failure: model.appControlFailure, invoke: { _ in select() })
                    }
                    if tabs.isEmpty { Text("No matching settings") }
                    Spacer()
                    CogletButton("Keyboard shortcuts  ?", id: "settings.shortcuts.open", registry: model.appControls,
                        window: "settings", route: model.selectedTab.route,
                        failure: model.appControlFailure) {
                            #if SOFTMAX_TEST_HOST
                            model.wireProofShortcutPresses += 1
                            #endif
                            model.keyboardShortcutsOpen = true
                        }
                        .keyboardShortcut("?", modifiers: [])
                }.padding(16).frame(width: 180)
                    .frame(maxHeight: .infinity, alignment: .topLeading)
                Divider()
                VStack(alignment: .leading, spacing: 0) {
                    Text(model.selectedTab.rawValue).softmaxFont(SoftmaxDesignTokens.fontTitle, weight: .semibold)
                        .accessibilityIdentifier("settings.detail.title")
                        .padding(SoftmaxDesignTokens.spacing[4])
                    Form {
                        Group {
                            switch model.selectedTab {
                            case .general: generalSections
                            case .voice: voiceSections
                            case .permissions: PermissionsSettings(model: model)
                            case .connections: connectionSections
                            case .plugins: PluginsSettings(model: model)
                            }
                            if let message = model.attentionMessage {
                                Section { Text(message).modifier(SoftmaxErrorText()).textSelection(.enabled) }
                            }
                        }
                        // Native grouped forms apply their own label hierarchy. Use
                        // the native primary style and a stronger body face so plain
                        // row copy remains legible at the supported 1x display scale.
                        .softmaxFont(SoftmaxDesignTokens.fontBody, weight: .semibold)
                        .foregroundStyle(.primary)
                        .listRowBackground(scheme == .dark ? SoftmaxDesignTokens.Dark.surface : SoftmaxDesignTokens.Light.surface)
                        .toggleStyle(.switch)
                    }
                    .formStyle(.grouped)
                    .scrollContentBackground(.hidden)
                    .background(scheme == .dark ? SoftmaxDesignTokens.Dark.background : SoftmaxDesignTokens.Light.background)
                }
                // Each route owns its native scroll/document and accessibility subtree.
                // Reusing the owner across differently sized pages can leave rendered
                // controls inside the viewport but outside its native hit region.
                .id(model.selectedTab)
                .frame(width: max(0, viewport.size.width - 181), height: viewport.size.height,
                       alignment: .topLeading)
            }
            .frame(width: viewport.size.width, height: viewport.size.height, alignment: .topLeading)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .modifier(SoftmaxTheme())
            .environment(\.groupedSettingsText, true)
            #if SOFTMAX_TEST_HOST
            .onAppear { capture(.viewAppear) }
            .onDisappear { capture(.viewDisappear) }
            .onChange(of: model.selectedTab) { capture(.viewSelection) }
            .onChange(of: query) { capture(.viewQuery) }
            .onChange(of: searchFocused) { capture(.viewFocus) }
            #endif
            .onReceive(NotificationCenter.default.publisher(for: .softmaxFilterInput)) { notification in
                guard let characters = notification.object as? String else { return }
                query += characters; searchFocused = true
            }
            .onExitCommand { if !query.isEmpty { query = "" } else { searchFocused = false } }
            .sheet(isPresented: $model.keyboardShortcutsOpen) {
                VStack(alignment: .leading, spacing: 16) {
                    Text("Keyboard shortcuts").softmaxFont(SoftmaxDesignTokens.fontTitle)
                    Text("⌘K  Commands and settings\n/ or type  Filter settings\n↑ ↓  Select section\nReturn  Open first match\nEsc  Clear search or stop Babybear talking\n⌘,  Settings\n\(model.hotkeyName)  Push-to-talk")
                    CogletButton("Done", id: "keyboard_shortcuts.done", registry: model.appControls,
                        window: "keyboard_shortcuts", route: "shortcuts", failure: model.appControlFailure) {
                            model.keyboardShortcutsOpen = false
                        }.keyboardShortcut(.cancelAction)
                }.padding(24)
                    .background(AppSheetOwner { old, new in
                        if new != nil || model.keyboardShortcutsNativeWindow === old {
                            model.keyboardShortcutsNativeWindow = new
                            model.synchronizeAppSurface?()
                        }
                    })
            }
    }

    private var settingsRadioFontSize: CGFloat { SoftmaxDesignTokens.fontBody * layoutTextScale }

    private var missingPermissions: Bool {
        model.permissions.microphone != .granted || model.permissions.inputMonitoring != .granted
            || model.settingsConsent.accessibility != "granted" || model.settingsConsent.screenRecording != "granted"
    }

    private var textSizeSelection: Binding<String> {
        let scales = ["standard": 1.0, "large": 1.3, "largest": 1.6]
        return Binding(
            get: { scales.first { $0.value == textScale }?.key ?? "" },
            set: { if let scale = scales[$0] { textScale = scale } }
        )
    }

    @ViewBuilder
    private var generalSections: some View {
        Section("Startup") {
            SettingsRow(title: "Show floating orb", subtitle: "Click for chat, right-click for voice, or drag to a screen edge.") {
                CogletToggle("Show floating orb", id: "floatingOrbToggle", registry: model.appControls,
                    window: "settings", route: "general", showsLabel: false, isOn: $model.orbEnabled, failure: model.appControlFailure)
            }
            LoginItemControls(model: model, window: "settings", route: "general", idPrefix: "settings.general")
        }
        Section("Appearance") {
            SettingsRow(title: "Theme") {
                Picker("Theme", selection: $appearance) {
                    ForEach(["System", "Light", "Dark"], id: \.self) { choice in
                        Text(choice).tag(choice)
                            .cogletPickerChoice(id: "settings.general.appearance." + choice.lowercased(),
                                registry: model.appControls, window: "settings", route: "general", label: choice,
                                selection: $appearance, choice: choice, failure: model.appControlFailure)
                    }
                }.pickerStyle(.segmented).labelsHidden().fixedSize()
                    .cogletPickerSelection(id: "settings.general.appearance", registry: model.appControls,
                        window: "settings", route: "general", label: "Theme", selection: $appearance,
                        choices: ["System", "Light", "Dark"].map { (value: $0, wire: $0) }, failure: model.appControlFailure)
            }
            SettingsRow(title: "Text size") {
                Picker("Text size", selection: textSizeSelection) {
                    ForEach(["standard", "large", "largest"], id: \.self) { choice in
                        Text(choice.capitalized).tag(choice)
                            .cogletPickerChoice(id: "settings.general.text_size." + choice,
                                registry: model.appControls, window: "settings", route: "general", label: choice.capitalized,
                                selection: textSizeSelection, choice: choice, failure: model.appControlFailure)
                    }
                }.pickerStyle(.segmented).labelsHidden().fixedSize()
                    .cogletPickerSelection(id: "settings.general.text_size", registry: model.appControls,
                        window: "settings", route: "general", label: "Text size", selection: textSizeSelection,
                        choices: ["standard", "large", "largest"].map { (value: $0, wire: $0) }, failure: model.appControlFailure)
            }
        }
        Section("Updates") {
            UpdatesView(updates: model.updates, registry: model.appControls, failure: model.appControlFailure)
        }
        if model.bears.offered { BearSettingsSection(looks: model.bears, model: model) }
    }

    @ViewBuilder
    private var voiceSections: some View {
        Section("Shortcuts") {
            SettingsRow(title: "Push-to-talk", subtitle: model.recordingKey
                ? "Press a key or chord. Modifier-only keys are supported." : "Hold to speak, release to send.") {
                HStack {
                    CogletButton(model.recordingKey ? "Cancel Recording" : model.hotkeyName,
                        id: "settings.hotkey.record", registry: model.appControls, window: "settings", route: "hotkey",
                        failure: model.appControlFailure, action: model.recordHotkey)
                        .font(.system(size: SettingsTypography.labelSize * layoutTextScale, design: .monospaced))
                        .buttonStyle(.bordered)
                    if model.keySource.keyCode != 61 || model.keySource.modifiers != 0 {
                        CogletButton("Reset", id: "settings.hotkey.reset", registry: model.appControls,
                            window: "settings", route: "hotkey", failure: model.appControlFailure, action: model.resetHotkey)
                    }
                }
            }
            SettingsRow(title: "Toggle mode", subtitle: "Press to start, press again to stop.") {
                CogletToggle("Toggle mode (press to start, press again to stop)", id: "settings.hotkey.toggle_mode",
                    registry: model.appControls, window: "settings", route: "hotkey", showsLabel: false,
                    isOn: $model.toggleMode, failure: model.appControlFailure)
            }
        }
        Section {
            VStack(alignment: .leading, spacing: 4) {
                Text("Voice route").softmaxFont(SoftmaxDesignTokens.fontBody).accessibilityHidden(true)
                // Both the group and its choices require sensitive Settings authority.
                CogletRadioGroup("Voice route", id: "settings.audio.voice_route", registry: model.appControls,
                    window: "settings", route: "hotkey", choices: [
                        .init(value: "local_mac", label: "On-device Mac speech", id: "settings.audio.voice_route.local_mac"),
                        .init(value: "openai_realtime", label: "OpenAI Realtime", id: "settings.audio.voice_route.openai_realtime"),
                        .init(value: "gemini_live", label: "Gemini Live", id: "settings.audio.voice_route.gemini_live"),
                        .init(value: "text", label: "Text only", id: "settings.audio.voice_route.text")
                    ], selection: Binding(
                        get: { model.preferredVoiceRoute.rawValue },
                        set: { if let route = VoiceRoute(rawValue: $0) { model.preferredVoiceRoute = route } }
                    ), fontSize: settingsRadioFontSize, sensitive: true, rowContent: { value in
                        AnyView(voiceRouteRow(value))
                    }, choiceHelp: { value in
                        let detail = voiceRouteDescription(value)
                        return model.activeVoiceRoute.rawValue == value ? "Active. " + detail : detail
                    }, failure: model.appControlFailure)
            }
<<<<<<< 771f8fcff00e99b947604c8948115d989cb0e573
            HandsFreeSettings(enabled: $model.handsFree,
                available: model.preferredVoiceRoute == .openaiRealtime || model.preferredVoiceRoute == .geminiLive,
                shortcut: model.hotkeyName)
=======
            SettingsRow(title: "Hands-Free", subtitle: "Requires a delegated live-voice Face runtime and Input Monitoring. Keep the microphone live during replies; audio goes to the selected provider. Press the talk key or Escape to stop.") {
                // Native-only consent: a provider or app-control invocation cannot enable capture.
                Toggle("Hands-Free", isOn: $model.handsFree).labelsHidden()
                    .accessibilityIdentifier("settings.audio.hands_free")
                    .disabled(model.handsFreeTransitioning || (model.preferredVoiceRoute != .openaiRealtime && model.preferredVoiceRoute != .geminiLive))
            }
>>>>>>> a895900830bdd5c3aa8825af7cead62a68307e33
            SpeechRecognitionSettings(readStatus: {
                model.testing ? .authorized : LocalSpeechInput.authorizationStatus()
            }, openSettings: { model.openPrivacy("Privacy_SpeechRecognition") })
            if let notice = model.voiceRouteNotice {
                Text(notice)
            }
            CogletToggle("Play sound cues", id: "settings.audio.sound_cues", registry: model.appControls,
                window: "settings", route: "hotkey", isOn: $model.startSound, failure: model.appControlFailure)
        } header: {
            Text("Audio")
        } footer: {
            SettingsSectionFooter(SettingsTypography.voicePrivacyNotice)
        }
    }

    private func voiceRouteDescription(_ value: String) -> String {
        switch value {
        case "local_mac": "Speech stays on this Mac."
        case "openai_realtime": "Sends captured audio to OpenAI."
        case "gemini_live": "Sends captured audio to Google."
        default: "Use chat without a voice provider."
        }
    }

    private func voiceRouteRow(_ value: String) -> some View {
        let titles = ["local_mac": "On-device Mac speech", "openai_realtime": "OpenAI Realtime",
                      "gemini_live": "Gemini Live", "text": "Text only"]
        return SettingsRow(title: titles[value] ?? value, subtitle: voiceRouteDescription(value)) {
            if model.activeVoiceRoute.rawValue == value { StatusPill(title: "Active") }
        }
        .environment(\.softmaxTextScale, layoutTextScale)
        .environment(\.colorScheme, scheme)
    }

    @ViewBuilder
    private var connectionSections: some View {
        Section("Hub pairing") {
            HubSettings(model: model)
        }
        Section("Your cogent") {
            // Tests and design captures must not depend on what is installed.
            CogentSharingRow(connection: model.cogentConnection, availability: model.testing ? .ready
                : model.hubConnection?.isLocalManaged == false ? .anotherRouter
                : CogentHubSupervisor.cloudflared(home: FileManager.default.homeDirectoryForCurrentUser) == nil ? .noCloudflared : .ready,
                registry: model.appControls, failure: model.appControlFailure) {
                    model.localHubSupervisor?.restart()
                    model.configureCogentConnection()
                }
        }
        Section("Connected Apps") {
            BrowserSettingsView(service: model.browserService, registry: model.appControls, failure: model.appControlFailure)
        }
        Section("macOS automation") {
            MacOSAutomationSettings(registry: model.appControls, failure: model.appControlFailure)
        }
        Section("Advanced & Developer") {
            RuntimeSettings(host: model.runtime, openLogs: model.openRuntimeLogs, restart: {
                #if SOFTMAX_TEST_HOST
                // Isolated UI proofs never start the installed runtime.
                guard !model.testing else { return }
                #endif
                model.mcpSettings.shutdown()
                model.ptt.cancel(); model.recognizer.cancel()
                Task { await model.restartRuntime() }
            }, registry: model.appControls, failure: model.appControlFailure)
            DisplaySurfacesSettings(model: model)
            AdvancedDisclosure(title: "Local MCP servers", pill: model.mcpSettings.enabled ? "Active" : "Off",
                tone: model.mcpSettings.enabled ? .good : .neutral, id: "settings.connections.mcp_disclosure",
                registry: model.appControls, failure: model.appControlFailure) {
                MCPSettings(owner: model.mcpSettings)
            }
            AdvancedDisclosure(title: "Signed browser-work session", pill: browserWorkPill.0,
                tone: browserWorkPill.1, id: "settings.connections.browser_work_disclosure",
                registry: model.appControls, failure: model.appControlFailure) {
                BrowserWorkSettingsView(shell: model)
            }
        }
    }

    private var browserWorkPill: (String, StatusPill.Tone) {
        guard let owner = model.realtimeVoice?.browserWork else { return ("Off", .neutral) }
        if owner.busy { return ("Running", .good) }
        return owner.selected ? ("Selected", .neutral) : ("Off", .neutral)
    }
}

struct LoginItemControls: View {
    @ObservedObject var model: ShellModel
    let window: String
    let route: String
    let idPrefix: String
    var body: some View {
        SettingsRow(title: "Launch at login", subtitle: model.loginItem == .requiresApproval
            ? "Approval is required in macOS Login Items." : "Start Softmax when you sign in.") {
            HStack(spacing: 12) {
                if model.loginItem == .requiresApproval {
                    CogletButton("Open Login Items…", id: "\(idPrefix).login_settings", registry: model.appControls,
                        window: window, route: route, sensitive: true, adapterSynchronous: false, failure: model.appControlFailure) {
                        if !model.testing { SMAppService.openSystemSettingsLoginItems() }
                    }
                }
                CogletToggle("Launch at login", id: "\(idPrefix).login_toggle", registry: model.appControls,
                    window: window, route: route, sensitive: true, adapterSynchronous: false, showsLabel: false,
                    isOn: Binding(get: { model.loginItem == .enabled || model.loginItem == .requiresApproval },
                                  set: { model.setLoginItem(enabled: $0) }), failure: model.appControlFailure)
                    .toggleStyle(.switch)
            }
        }
    }
}

struct OnboardingView: View {
    @ObservedObject var model: ShellModel
    var openSettings: () -> Void
    var finish: () -> Void
    private var step: Int {
        get { model.onboardingStep }
        nonmutating set { model.onboardingStep = newValue }
    }
    var frameChanged: (String, CGRect) -> Void = { _, _ in }
    var welcomeCopy: String {
        "Softmax lives in your menu bar. Babybear stays nearby when you need it, out of the way when you don’t."
    }
    var voiceCopy: String {
        model.toggleMode
            ? "Microphone access is used when you press \(model.hotkeyName) to talk. Press again to send. No always-on listening."
            : "Microphone access is used when you hold \(model.hotkeyName) to talk. Release to send. No always-on listening."
    }
    var monitoringCopy: String {
        "Input Monitoring lets \(model.hotkeyName) activate push-to-talk outside Softmax. Typed text is not retained."
    }
    private func copyText(_ text: String, id: String) -> some View {
        Text(text).fixedSize(horizontal: false, vertical: true)
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { frameChanged(id, $0) }
    }
    private let titles = ["Welcome to Softmax", "Voice & shortcut", "Hub & ready"]
    private var route: String { ["welcome", "permissions", "hub"][step] }
    /// Both ViewThatFits layouts use these ids; only the chosen layout is mounted, and a
    /// duplicate mount would surface through appControlFailure rather than be hidden.
    @ViewBuilder private var inputMonitoringButtons: some View {
        CogletButton("Request Input Monitoring", id: "onboarding.permissions.request_input_monitoring",
            registry: model.appControls, window: "onboarding", route: "permissions", sensitive: true,
            adapterSynchronous: false,
            failure: model.appControlFailure) { model.requestInputMonitoring() }
        CogletButton("Input Monitoring Settings", id: "onboarding.permissions.input_monitoring_settings",
            registry: model.appControls, window: "onboarding", route: "permissions", sensitive: true,
            adapterSynchronous: false,
            failure: model.appControlFailure) { model.openPrivacy("Privacy_ListenEvent") }
    }
    private func advance() {
        if step < 2 { step += 1 } else { finish() }
    }
    @ViewBuilder private var advanceButton: some View {
        #if SOFTMAX_TEST_HOST
        if model.testing && step == 0 && ProcessInfo.processInfo.arguments.contains("--catalog-omit-welcome-continue-registration") {
            // App-local negative control: preserve native semantics, omit only the mount.
            Button("Continue", action: advance)
                .accessibilityIdentifier("onboarding.continue")
                .keyboardShortcut(.defaultAction)
        } else {
            registeredAdvanceButton
        }
        #else
        registeredAdvanceButton
        #endif
    }
    private var registeredAdvanceButton: some View {
        CogletButton(step < 2 ? "Continue" : "Finish", id: step < 2 ? "onboarding.continue" : "onboarding.finish",
            registry: model.appControls, window: "onboarding", route: route,
            failure: model.appControlFailure, action: advance)
            .keyboardShortcut(.defaultAction)
    }
    var body: some View {
        VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[3]) {
            Text("\(step + 1) of 3").softmaxFont(SoftmaxDesignTokens.fontBody, weight: .medium)
            Text(titles[step]).softmaxFont(SoftmaxDesignTokens.fontDisplay, weight: .semibold)
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { frameChanged("title", $0) }
            ScrollView {
                VStack(alignment: .leading, spacing: SoftmaxDesignTokens.spacing[3]) {
                Image("onboarding-\(["welcome", "permissions", "hub"][step])").resizable().scaledToFit()
                    .frame(height: step == 1 ? 48 : 100).frame(maxWidth: .infinity).accessibilityHidden(true)
                DesignGroup(label: titles[step]) {
                    switch step {
                    case 0:
                        Text("Speak without switching apps.").softmaxFont(SoftmaxDesignTokens.fontTitle)
                        copyText(welcomeCopy, id: "welcome")
                        Text("Microphone and global shortcut access are optional. You choose when audio is live.")
                    case 1:
                        Text("Let Softmax hear you.").softmaxFont(SoftmaxDesignTokens.fontTitle, weight: .semibold)
                        copyText(voiceCopy, id: "voice")
                        MicrophoneControls(model: model, window: "onboarding", route: "permissions", idPrefix: "onboarding.permissions")
                        Divider()
                        copyText(monitoringCopy, id: "monitoring")
                        Text("Input Monitoring: \(model.permissions.inputMonitoring.displayLabel)")
                        ViewThatFits(in: .horizontal) {
                            HStack { inputMonitoringButtons }
                            VStack(alignment: .leading) { inputMonitoringButtons }
                        }
                    default:
                        HubSettings(model: model, window: "onboarding", route: "hub", idPrefix: "onboarding.hub",
                            showsDevelopmentWarning: false)
                        LoginItemControls(model: model, window: "onboarding", route: "hub", idPrefix: "onboarding.hub")
                        Text(model.permissions.canUseGlobalPushToTalk && model.hasWorkingRouter
                            ? "Voice is ready · \(model.toggleMode ? "press" : "hold") \(model.hotkeyName) in any app to talk to Babybear."
                            : "Voice not set up · return to Settings to review permissions and connection.")
                    }
                }
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { frameChanged("page", $0) }
                if let message = model.attentionMessage { Text(message).modifier(SoftmaxErrorText()) }
                }
            }
            HStack {
                CogletButton("Open Settings…", id: "onboarding.open_settings", registry: model.appControls,
                    window: "onboarding", route: route, failure: model.appControlFailure, action: openSettings)
                Spacer()
                if step > 0 {
                    CogletButton("Back", id: "onboarding.back", registry: model.appControls, window: "onboarding",
                        route: route, failure: model.appControlFailure) { step -= 1 }
                }
                advanceButton
            }
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { frameChanged("footer", $0) }
        }.padding(SoftmaxDesignTokens.spacing[4]).frame(minWidth: 620, minHeight: 600).modifier(SoftmaxTheme())
    }
}
