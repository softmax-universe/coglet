import Foundation

/// The coglets that run outside this app's own runtime: the ones connected to its hub,
/// other coglet programs on this Mac, and the person's coglets on Cogora.
/// Plain values and their projection into the Console snapshot. No I/O here.
struct ConsoleCohort: Equatable, Sendable {
    struct Domain: Equatable, Sendable {
        var name: String
        var label: String
        var coglet: String
        var inFront: Bool
        /// The program that connected it.
        var pid: Int32?
    }
    struct Hub: Equatable, Sendable {
        var face: String
        var facePresent: Bool
        var attention: String
        var domains: [Domain]
    }
    /// A helper of this app that has a node of its own in the Console, and so no row among the programs.
    enum Helper: Equatable, Sendable { case hub, runtime }
    struct Program: Equatable, Sendable {
        var pid: Int32
        var path: String
        /// Its own, with that of its workers that have no row. See `Tally` for the processor time.
        var use: Use?
        var helper: Helper?
    }
    /// A process of this user.
    struct Running: Equatable, Sendable {
        var pid: Int32
        var parent: Int32
        var path: String
        /// When it started, in milliseconds since 1970. With the pid it tells one process from another.
        var started: Double = 0
    }
    /// What the rows have used, from one read to the next. The page takes processor time for a
    /// counter, so a row's must not fall when a worker ends, nor jump when one joins it.
    struct Tally: Equatable, Sendable {
        struct Key: Hashable, Sendable {
            var pid: Int32
            var started: Double
        }
        /// The processor time of each process when it was last measured.
        var measured: [Key: Double] = [:]
        /// The processor time of each row: what it began with, and what its processes added since.
        var rows: [Key: Double] = [:]
        /// When the last read began, in milliseconds since 1970.
        var at: Double?
        /// The running processes that were seen as the local hub. One that was stopped can run on for
        /// a moment, and is not the runtime's then.
        var hubs: Set<Key> = []
    }
    /// What a program has used of this Mac.
    struct Use: Equatable, Sendable {
        /// Milliseconds since 1970.
        var at: Double
        var cpuSeconds: Double
        var residentBytes: Double
    }
    /// What Cogora counted of a coglet since Cogora started. Nil is a number it did not send.
    struct Counts: Equatable, Sendable {
        var steps: Int?
        var failed: Int?
        var busySeconds: Double?
        var sent: Int?
    }
    struct CloudCoglet: Equatable, Sendable {
        var id: String
        var path: String
        var status: String
        var owner = ""
        /// What it is for, if somebody said.
        var role = ""
        var about = ""
        /// Nil if Cogora did not send it.
        var waiting: Int?
        var counts = Counts()
        var revision = ""
        /// A path or a coglet id.
        var manager: String?
        var targets: [String] = []
    }
    /// `refused`: signed in, but Cogora does not let this account list coglets.
    enum Cloud: Equatable, Sendable { case loading, noTool, signedOut, signingIn, refused, failed, loaded }

    /// Whether this Mac was read since the Console opened.
    var macRead = false
    /// Nil until it is read, and while the hub on this Mac does not answer. One missed answer
    /// leaves the last one here (`ConsoleCohortReader`).
    var hub: Hub?
    var programs: [Program] = []
    var cloud: Cloud = .loading
    /// A sign-in that was asked for ended without one, or could not be started.
    var signInUnfinished = false
    /// The last list that Cogora gave. After a failed or refused read it stays, with every status unknown.
    var cloudCoglets: [CloudCoglet] = []
    /// Cogora had more coglets than the list holds.
    var cloudHasMore = false
    /// When that list was read, in milliseconds since 1970.
    var cloudReadAt: Double?

    static let mostCloudCoglets = 1_000

    /// What one read of Cogora, which ended at `at`, makes of the cloud part. A list counts only
    /// if it was loaded. A failed or refused read keeps the last one; without a sign-in none is kept.
    mutating func readCloud(_ state: Cloud, coglets: [CloudCoglet] = [], hasMore: Bool = false, at: Double) {
        cloud = state
        if state == .loaded || state == .refused { signInUnfinished = false }
        switch state {
        case .loaded:
            cloudCoglets = coglets
            cloudHasMore = hasMore
            cloudReadAt = at
        case .failed, .refused: break
        default:
            cloudCoglets = []
            cloudHasMore = false
        }
    }
}

// MARK: - Reading answers

extension ConsoleCohort {
    private static func text(_ value: Any?, _ most: Int = 512) -> String? {
        guard let value = value as? String, !value.isEmpty else { return nil }
        return ConsoleInspectionBridge.clip(value, most)
    }

    /// The hub's answer to `{"kind":"cohort"}`.
    static func hub(from reply: [String: Any]) -> Hub? {
        guard reply["kind"] as? String == "cohort",
              let face = reply["face"] as? [String: Any], let faceID = text(face["coglet"]),
              let attention = text(reply["attention"]),
              let rows = reply["domains"] as? [[String: Any]] else { return nil }
        var seen = Set<String>()
        let domains: [Domain] = rows.compactMap { row in
            guard let name = text(row["domain"]), let coglet = text(row["coglet"]), seen.insert(name).inserted else { return nil }
            return Domain(name: name, label: text(row["label"]) ?? name, coglet: coglet,
                          inFront: row["in_front"] as? Bool ?? false, pid: (row["pid"] as? Int).flatMap(Int32.init(exactly:)))
        }
        return Hub(face: faceID, facePresent: face["present"] as? Bool ?? false, attention: attention, domains: domains)
    }

    /// One page of Cogora's `GET /v1/coglets?links=true`. Nil if it is not one.
    static func cloudPage(from data: Data) -> (coglets: [CloudCoglet], next: String?)? {
        guard let page = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let rows = page["coglets"] as? [[String: Any]] else { return nil }
        let coglets: [CloudCoglet] = rows.compactMap { row in
            guard let id = text(row["coglet_id"]), let path = text(row["path"]), path.hasPrefix("/"),
                  path.contains(where: { $0 != "/" }) else { return nil }
            let links = row["links"] as? [String: Any] ?? [:]
            let metrics = links["metrics"] as? [String: Any] ?? [:]
            func count(_ key: String) -> Int? { (metrics[key] as? Int).flatMap { $0 >= 0 ? $0 : nil } }
            // The sum of those that were sent.
            let failures = ["steps_trapped", "steps_aborted", "steps_budget_exceeded"].compactMap(count)
            let counts = Counts(
                steps: count("steps_committed"), failed: failures.isEmpty ? nil : failures.reduce(0, +),
                busySeconds: (metrics["total_step_seconds"] as? Double).flatMap { $0 >= 0 ? $0 : nil },
                sent: count("routed_sent"))
            return CloudCoglet(id: id, path: path, status: text(row["status"]) ?? "unknown",
                               owner: text(row["owner"]) ?? "", role: text(row["role"]) ?? "", about: text(row["description"]) ?? "",
                               waiting: count("queue_depth"), counts: counts,
                               revision: text(links["revision"]) ?? "", manager: text(links["managed_by"]),
                               targets: (links["route_targets"] as? [Any] ?? []).prefix(200).compactMap { text($0) })
        }
        return (coglets, text(page["next_cursor"], 4096))
    }

    /// Whether the program at `path` runs coglets.
    static func isCogletProgram(_ path: String) -> Bool {
        let name = (path as NSString).lastPathComponent
        return name == "cogletd" || name.hasPrefix("cogletd-") || name == "coglet-hub" || name.hasSuffix("-coglet-companion")
    }

    /// The coglet programs to list, this app's helpers, and the program behind every app domain
    /// (`connected`) whatever its name or place. A coglet program that another one started is a
    /// worker: it is not listed, and what it used counts for the nearest program above it that is
    /// listed or connected.
    /// So no process counts twice. A program whose own use can't be read has none.
    ///
    /// Of this app's own helpers, those that it (`app`) started have a `helper`: the local hub,
    /// whose pid is `hub`, and the runtime's: its `cogletd`, or the browser host that it starts in
    /// its place. The `coglet-hub` that the runtime starts to route its work is the app's child too,
    /// and counts as a worker of the runtime.
    ///
    /// A row begins with the processor time of its processes. From then on each read (`at`, when it
    /// began) adds what each of them used since it was last measured: a worker that ended stays in
    /// the total, and one that joins the row brings none of its earlier time. Memory is a plain sum.
    static func programs(of running: [Running], excluding own: String, connected: Set<Int32>,
                         app: Int32? = nil, hub: Int32? = nil,
                         at: Double, tally: inout Tally, use: (Int32) -> Use?) -> [Program] {
        let coglets = Dictionary(running.filter { isCogletProgram($0.path) }.map { ($0.pid, $0) },
                                 uniquingKeysWith: { first, _ in first })
        func key(_ process: Running) -> Tally.Key { .init(pid: process.pid, started: process.started) }
        func name(_ process: Running) -> String { (process.path as NSString).lastPathComponent }
        let helpers = running.filter { $0.parent == app && $0.path.hasPrefix(own) && !connected.contains($0.pid) }
        let localHub = helpers.first { $0.pid == hub && name($0) == "coglet-hub" }
        var hubs = tally.hubs.intersection(running.map(key))
        if let localHub { hubs.insert(key(localHub)) }
        let hosts: Set<String> = ["cogletd", "coglet-browser-host", "coglet-router-receiver"]
        let ofRuntime = helpers.filter { (hosts.contains(name($0)) || name($0) == "coglet-hub") && !hubs.contains(key($0)) }
        let runtime = ofRuntime.filter { hosts.contains(name($0)) }.min { ($0.started, $0.pid) < ($1.started, $1.pid) }
        let runtimeWorkers = Set(ofRuntime.map(\.pid))
        /// The coglet program whose worker this one is. One of this app's takes in no outside one.
        func starter(of process: Running) -> Running? {
            if let runtime, process.pid != runtime.pid, runtimeWorkers.contains(process.pid) { return runtime }
            guard coglets[process.pid] != nil, let above = coglets[process.parent],
                  !above.path.hasPrefix(own) || process.path.hasPrefix(own) else { return nil }
            return above
        }
        var workers: [Int32: [Running]] = [:]
        for coglet in Array(coglets.values) + ofRuntime.filter({ coglets[$0.pid] == nil }) {
            var top = coglet, passed: Set<Int32> = [coglet.pid]
            // The list is not read at one instant, so a reused pid could close a circle.
            while !connected.contains(top.pid), let above = starter(of: top), passed.insert(above.pid).inserted { top = above }
            if top.pid != coglet.pid { workers[top.pid, default: []].append(coglet) }
        }
        let before = tally
        var next = Tally(at: at, hubs: hubs)
        /// Its use, and how much processor time is new in it.
        func measure(_ process: Running) -> (use: Use, added: Double)? {
            let key = Tally.Key(pid: process.pid, started: process.started)
            let was: Double? = before.measured[key]
            guard let now = use(process.pid) else {
                next.measured[key] = was
                return nil
            }
            next.measured[key] = now.cpuSeconds
            if let was { return (now, max(0, now.cpuSeconds - was)) }
            // All the time of a process that started after the last read is new.
            if let last = before.at, process.started > last { return (now, now.cpuSeconds) }
            return (now, 0)
        }
        var programs: [Program] = []
        for process in running {
            let helper: Helper? = process.pid == localHub?.pid ? .hub : process.pid == runtime?.pid ? .runtime : nil
            guard helper != nil || connected.contains(process.pid)
                    || (coglets[process.pid] != nil && !process.path.hasPrefix(own) && starter(of: process) == nil)
            else { continue }
            let rowKey = key(process)
            let mine = measure(process)
            var lifetime = mine?.use.cpuSeconds ?? 0, added = mine?.added ?? 0, memory = mine?.use.residentBytes ?? 0
            for worker in workers[process.pid] ?? [] {
                guard let more = measure(worker) else { continue }
                lifetime += more.use.cpuSeconds
                added += more.added
                memory += more.use.residentBytes
            }
            var total: Double? = before.rows[rowKey].map { $0 + added }
            if total == nil, mine != nil { total = lifetime }
            next.rows[rowKey] = total
            var sum: Use? = mine?.use
            if let total {
                sum?.cpuSeconds = total
                sum?.residentBytes = memory
            }
            programs.append(Program(pid: process.pid, path: process.path, use: sum, helper: helper))
        }
        tally = next
        return programs.sorted { $0.pid < $1.pid }
    }

    /// `…/reachy-control/packages/bin/cogletd-darwin-arm64` is "reachy-control": the folder of
    /// the project says more than a file name that every project uses.
    static func programLabel(_ path: String) -> String {
        let name = (path as NSString).lastPathComponent
        if name.hasSuffix("-coglet-companion") { return String(name.dropLast("-coglet-companion".count)) }
        let plain: Set<String> = ["bin", "packages", "target", "debug", "release", "build", "dist", "out", "libexec",
                                  "Helpers", "Contents", "MacOS", "Resources", "node_modules", ".bin", "/"]
        let folder = (path as NSString).deletingLastPathComponent
        guard let project = (folder as NSString).pathComponents.last(where: { !plain.contains($0) }) else { return name }
        return project.hasSuffix(".app") ? String(project.dropLast(4)) : project
    }
}

// MARK: - Project names

/// The person's project names as the Console last read them, so that speech recognition on this
/// Mac can expect them after the Console closes. Names only, in memory only, never logged.
struct ProjectNames: Equatable, Sendable {
    private(set) var local: [String] = []
    private(set) var cloud: [String] = []
    var all: [String] { local + cloud }

    /// A part that was not read yet, or failed to be read, keeps its names.
    mutating func note(_ cohort: ConsoleCohort) {
        if cohort.macRead { local = cohort.localProjectNames }
        switch cohort.cloud {
        case .loaded: cloud = cohort.cloudProjectNames
        case .signedOut, .noTool: cloud = []
        case .loading, .signingIn, .refused, .failed: break
        }
    }
}

extension ConsoleCohort {
    /// The project folders of the coglet programs on this Mac that are not this app's helpers.
    var localProjectNames: [String] {
        // Folders that hold programs of any project, and the home folder.
        let shared: Set<String> = ["usr", "local", "opt", "homebrew", "tmp", "private", "var", "Users",
                                   "Applications", "Library", "Desktop", "Documents", "Downloads", NSUserName()]
        return programs.compactMap { program in
            guard program.helper == nil, Self.isCogletProgram(program.path) else { return nil }
            let label = Self.programLabel(program.path)
            // The file name stands in where no folder says more.
            guard label != (program.path as NSString).lastPathComponent, !label.hasPrefix("."),
                  !shared.contains(label) else { return nil }
            return label
        }
    }

    /// `name` of each `/user/<person>/<name>/…` on Cogora.
    var cloudProjectNames: [String] {
        cloudCoglets.compactMap { coglet in
            let parts = coglet.path.split(separator: "/")
            return parts.count >= 3 && parts[0] == "user" ? String(parts[2]) : nil
        }
    }
}

// MARK: - Snapshot

extension ConsoleCohort {
    struct Projection {
        var summary: String
        var groups: [[String: Any]]
        var edges: [[String: Any]]
    }

    /// `remoteHub`: this Mac's hub is elsewhere, so the app starts none here.
    /// `now` and `calendar` say how the time of an older cloud list is written.
    func projection(remoteHub: Bool, now: Date = Date(), calendar: Calendar = .autoupdatingCurrent) -> Projection {
        let (local, localEdges) = localGroup(remoteHub: remoteHub)
        let (cloud, cloudEdges) = cloudGroup(now: now, calendar: calendar)
        let here = local["children"] as? [[String: Any]] ?? []
        let mac = macRead || hub != nil ? "\(here.count) on this Mac" : "Reading this Mac…"
        let there = cloudCoglets.isEmpty && self.cloud != .loaded ? "cloud not read"
            : cloudHasMore ? "only the first \(cloudCoglets.count) in the cloud shown" : "\(cloudCoglets.count) in the cloud"
        return Projection(summary: "\(mac) · \(there)", groups: [local, cloud], edges: localEdges + cloudEdges)
    }

    private func localGroup(remoteHub: Bool) -> (group: [String: Any], edges: [[String: Any]]) {
        var children: [[String: Any]] = [], edges: [[String: Any]] = []
        // One program may have connected several domains. Its use is on one row, so that sums stay right.
        var counted = Set<Int32>()
        func add(_ id: String, _ label: String, _ status: String, _ subtitle: String, role: String, _ about: String,
                 pid: Int32? = nil, onHub: Bool = true, segment: String? = nil) {
            var node: [String: Any] = ["id": id, "label": label, "kind": "coglet", "status": status,
                                       "subtitle": subtitle, "role": role, "description": about]
            if let segment { node["segment"] = segment }
            if let pid {
                let use = counted.insert(pid).inserted ? programs.first { $0.pid == pid }?.use : nil
                node["stats"] = Self.stats(of: pid, use)
            }
            children.append(node)
            if onHub { edges.append(Self.wire("sub.hub", id, "data")) }
        }
        if let hub {
            add("local.face", "Babybear", hub.facePresent ? "running" : "idle",
                hub.facePresent ? "connected" : "not connected", role: "The face you talk to", hub.face)
            add("local.attention", "Attention", "running", "in the hub",
                role: "Follows which app you are using", hub.attention)
            for domain in hub.domains {
                // "computer" is this app's own registration, not an app coglet. The hub also calls it
                // in front whenever no app domain matches, so that says nothing about it.
                let own = domain.name == "computer"
                add("local.app.\(domain.name)", own ? "Softmax app" : domain.label, "running",
                    domain.inFront && !own ? "connected · in front" : "connected",
                    role: own ? "Softmax's own handler for all that no app coglet covers; numbers are the Softmax app's"
                        : "Coglet of the app domain \(domain.name)",
                    domain.coglet, pid: domain.pid)
            }
        }
        // A program that connected a coglet to the hub is there already, as that coglet.
        let connected = Set(hub?.domains.compactMap(\.pid) ?? [])
        let apart = programs.filter { $0.helper == nil && !connected.contains($0.pid) }
        // Programs of one project have one name. The page makes a row's address of its name
        // without spaces, so that is what has to differ from every other row's here.
        func unspaced(_ label: String) -> String { label.filter { !$0.isWhitespace } }
        let names = children.compactMap { $0["label"] as? String } + apart.map { Self.programLabel($0.path) }
        let uses = Dictionary(names.map { (unspaced($0), 1) }, uniquingKeysWith: +)
        for program in apart {
            var label = Self.programLabel(program.path)
            let shared = uses[unspaced(label), default: 0] > 1
            if shared { label += " · pid \(program.pid)" }
            add("local.program.\(program.pid)", label, "running",
                "\((program.path as NSString).lastPathComponent) · pid \(program.pid)",
                role: "Runs its own coglets, apart from this app's hub", (program.path as NSString).abbreviatingWithTildeInPath,
                pid: program.pid, onHub: false, segment: shared ? unspaced(label) : nil)
        }
        // A hub that answers is shown, even where none should have been started.
        let (status, subtitle) = hub != nil ? ("healthy", "connected to the hub, and other coglet programs")
            : !macRead ? ("unknown", "Reading this Mac…")
            : remoteHub ? ("idle", "This Mac uses a remote hub, so no local one runs here")
            : ("unknown", "Softmax's hub isn't answering")
        return (["id": "local", "segment": "Mac", "label": "On this Mac", "kind": "group",
                 "status": status, "subtitle": subtitle, "children": children], edges)
    }

    /// The node of the Console with what its helper of this app uses, if that was measured.
    /// A remote hub (`remoteHub`) is not measured, whatever still runs here.
    func measured(_ node: [String: Any], remoteHub: Bool) -> [String: Any] {
        let helper: Helper? = switch node["id"] as? String {
        case "sub.hub": remoteHub ? nil : .hub
        case "softmax.runtime": .runtime
        default: nil
        }
        guard let helper, let program = programs.first(where: { $0.helper == helper }), let use = program.use
        else { return node }
        var node = node
        node["stats"] = Self.stats(of: program.pid, use)
        return node
    }

    private static func stats(of pid: Int32, _ use: Use?) -> [String: Any] {
        guard let use else { return ["pid": Int(pid)] }
        return ["pid": Int(pid), "at": use.at, "busySeconds": use.cpuSeconds, "rssBytes": use.residentBytes]
    }

    /// Never active: the hub and Cogora tell who is connected to whom, not what passes between them.
    private static func wire(_ source: String, _ target: String, _ stream: String) -> [String: Any] {
        ["id": "\(stream):\(source)>\(target)", "source": source, "target": target, "stream": stream, "active": false]
    }

    /// Cogora's coglets by path, with a folder wherever a path leads through no coglet.
    private final class Folder {
        let path: String
        var coglet: CloudCoglet?
        var children: [Folder] = []
        init(_ path: String) { self.path = path }
        /// The coglets in it, itself included.
        var count: Int { children.reduce(coglet == nil ? 0 : 1) { $0 + $1.count } }
        /// A folder with nothing but one entry is shown as part of that entry's name.
        var shortened: Folder {
            var end = self
            while end.coglet == nil, end.children.count == 1 { end = end.children[0] }
            return end
        }
    }

    /// Says that the list shown is an older one, and from when: the date too if that was not today.
    private func olderList(now: Date, calendar: Calendar) -> String {
        guard let cloudReadAt else { return "This is what was there last" }
        let read = Date(timeIntervalSince1970: cloudReadAt / 1000)
        func written(_ date: Date.FormatStyle.DateStyle, _ time: Date.FormatStyle.TimeStyle) -> String {
            read.formatted(Date.FormatStyle(date: date, time: time, locale: calendar.locale ?? .autoupdatingCurrent,
                                            calendar: calendar, timeZone: calendar.timeZone))
        }
        let day = calendar.isDate(read, inSameDayAs: now) ? "" : "on \(written(.abbreviated, .omitted)) "
        return "This is what was there \(day)at \(written(.omitted, .shortened))"
    }

    private func cloudGroup(now: Date, calendar: Calendar) -> (group: [String: Any], edges: [[String: Any]]) {
        let top = Folder("")
        var folders = ["": top], byID: [String: String] = [:]
        for coglet in cloudCoglets {
            var folder = top
            for part in coglet.path.split(separator: "/") {
                let path = "\(folder.path)/\(part)"
                if let known = folders[path] { folder = known; continue }
                let child = Folder(path)
                folder.children.append(child); folders[path] = child; folder = child
            }
            guard folder.coglet == nil else { continue }
            folder.coglet = coglet
            byID[coglet.id] = folder.path
        }

        let fresh = cloud == .loaded
        func draw(_ folder: Folder, under parent: String) -> [String: Any] {
            let kids = drawAll(folder)
            let name = String(folder.path.dropFirst(parent.count + 1))
            var node: [String: Any] = ["id": "cloud:\(folder.path)", "label": name, "segment": name, "children": kids,
                                       // The Console lays out what is inside a group, so a coglet with some is one too.
                                       "kind": kids.isEmpty ? "coglet" : "group"]
            if let coglet = folder.coglet {
                node["cogletType"] = "coglet"
                node["status"] = fresh ? Self.status(coglet.status) : "unknown"
                let waiting = coglet.waiting.map { " · \($0) waiting" } ?? ""
                node["subtitle"] = fresh ? "\(coglet.status)\(waiting)" : "last seen \(coglet.status)"
                node["role"] = coglet.role
                // The best there is where nobody stated a role.
                if coglet.role.isEmpty, !coglet.about.isEmpty { node["note"] = coglet.about }
                // An old answer says nothing about now.
                if fresh { node["stats"] = stats(of: coglet) }
                node["description"] = [coglet.about, folder.path, coglet.owner].filter { !$0.isEmpty }.joined(separator: " · ")
            } else {
                node["cogletType"] = "directory"
                node["status"] = "idle"
                // Of a cut list, a folder may hold more than these.
                node["subtitle"] = (folder.count == 1 ? "1 coglet" : "\(folder.count) coglets") + (cloudHasMore ? " shown" : "")
                node["description"] = folder.path
            }
            return node
        }
        func stats(of coglet: CloudCoglet) -> [String: Any] {
            var stats: [String: Any] = ["owner": coglet.owner, "code": String(coglet.revision.prefix(12))]
            let counts = coglet.counts
            if let waiting = coglet.waiting { stats["waiting"] = waiting }
            if let steps = counts.steps { stats["steps"] = steps }
            if let failed = counts.failed { stats["failed"] = failed }
            // The page takes busy time without steps for the processor time of a program.
            if counts.steps != nil, let busy = counts.busySeconds { stats["busySeconds"] = busy }
            if let sent = counts.sent { stats["sent"] = sent }
            // When the numbers were read, if there are any.
            if let cloudReadAt, ["waiting", "steps", "failed", "sent"].contains(where: { stats[$0] != nil }) { stats["at"] = cloudReadAt }
            return stats
        }
        func drawAll(_ folder: Folder) -> [[String: Any]] {
            folder.children.map(\.shortened).sorted { $0.path < $1.path }.map { draw($0, under: folder.path) }
        }

        // `/user/me` holds everything, so the group stands for it instead of a box in a box.
        let start = top.shortened
        let children = start.coglet == nil ? drawAll(start) : [draw(start, under: "")]
        let running = cloudCoglets.filter { $0.status == "running" }.count
        let shown = "Only the first \(cloudCoglets.count) are shown"
        let counted = cloudHasMore ? "\(shown) · \(running) of them running" : "\(running) of \(cloudCoglets.count) running"
        let older = cloudCoglets.isEmpty ? nil : olderList(now: now, calendar: calendar) + (cloudHasMore ? ". \(shown)" : "")
        let refused = "Cogora did not allow this account to list coglets"
        let subtitle: String = switch cloud {
        case .loading: "Reading your coglets on Cogora…"
        case .noTool: "Install cloudflared to see your coglets on Cogora"
        case .signedOut: signInUnfinished ? "The sign-in did not finish. You can try again."
            : "Sign in to see your coglets on Cogora"
        case .signingIn: "Finish signing in, in your browser"
        case .refused: older.map { "\(refused). \($0)" } ?? refused
        case .failed: older.map { "Can't read Cogora now. \($0)" } ?? "Can't read your coglets on Cogora"
        case .loaded: counted + (start.coglet == nil && !start.path.isEmpty ? " · \(start.path)" : "")
        }
        let status = switch cloud {
        case .loaded: "healthy"
        case .signedOut, .noTool, .refused: "attention"
        case .loading, .signingIn, .failed: "unknown"
        }

        // Only between coglets that are shown. One inside its manager needs no wire to say so.
        var edges: [[String: Any]] = [], seen = Set<String>()
        func connect(_ source: String?, _ target: String?, _ stream: String) {
            // The paths as drawn: Swift finds a folder by another spelling of the same Unicode text, the page doesn't.
            guard let from = source.flatMap({ folders[$0] }), let to = target.flatMap({ folders[$0] }),
                  from !== to, from.coglet != nil, to.coglet != nil else { return }
            guard seen.insert("\(stream):\(from.path)>\(to.path)").inserted else { return }
            edges.append(Self.wire("cloud:\(from.path)", "cloud:\(to.path)", stream))
        }
        for folder in folders.values.sorted(by: { $0.path < $1.path }) {
            guard let coglet = folder.coglet else { continue }
            if let manager = coglet.manager.map({ byID[$0] ?? $0 }), !folder.path.hasPrefix("\(manager)/") {
                connect(manager, folder.path, "policy")
            }
            for target in coglet.targets { connect(folder.path, byID[target] ?? target, "data") }
        }
        return (["id": "cloud", "segment": "Cloud", "label": "Cloud", "kind": "group", "status": status,
                 "subtitle": subtitle, "children": children], edges)
    }

    private static func status(_ raw: String) -> String {
        switch raw {
        case "running", "paused", "faulted", "stopped": raw
        case "created": "stopped"
        default: "unknown"
        }
    }
}
