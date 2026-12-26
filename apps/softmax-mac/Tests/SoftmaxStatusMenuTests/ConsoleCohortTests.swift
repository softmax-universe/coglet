import Foundation
import XCTest
@testable import SoftmaxCore
@testable import Softmax

@MainActor
private final class CohortHubStore: HubStore {
    private let saved: HubPairing?
    init(saved: HubPairing?) { self.saved = saved }
    func loadKey() throws -> Data? { Data(repeating: 1, count: 32) }
    func saveKey(_ value: Data) throws { XCTFail("Unexpected identity write") }
    func deleteKey() throws { XCTFail("Unexpected identity deletion") }
    func loadHub() throws -> HubPairing? { saved }
    func saveHub(_ value: HubPairing?) throws { XCTFail("Unexpected hub write") }
}

/// Never answers.
@MainActor
private final class CohortHubLink: HubLink {
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {}
    func connect(_ pairing: HubPairing) throws {}
    func stop() {}
}

/// The coglets outside this app's runtime: what is read from the hub and Cogora, and how the Console shows it.
@MainActor
final class ConsoleCohortTests: XCTestCase {
    private func cloud(_ path: String, status: String = "running", manager: String? = nil, targets: [String] = []) -> ConsoleCohort.CloudCoglet {
        .init(id: "id-\(path)", path: path, status: status, owner: "user:me", manager: manager, targets: targets)
    }
    private func snapshot(_ cohort: ConsoleCohort) -> [String: Any] {
        ConsoleSnapshotBuilder.build(model: ShellModel(testing: true), cohort: cohort)
    }
    private func all(_ node: [String: Any]) -> [[String: Any]] {
        [node] + (node["children"] as? [[String: Any]] ?? []).flatMap(all)
    }
    private func nodes(_ snapshot: [String: Any]) -> [String: [String: Any]] {
        let roots = [snapshot["root"] as! [String: Any]] + (snapshot["externals"] as! [[String: Any]]) + (snapshot["substrates"] as! [[String: Any]])
        let list = roots.flatMap(all)
        let byID = Dictionary(list.map { ($0["id"] as! String, $0) }, uniquingKeysWith: { first, _ in first })
        XCTAssertEqual(byID.count, list.count, "the Console refuses a snapshot with an id twice")
        return byID
    }

    func testProjectNamesAreTakenFromWhatTheConsoleRead() {
        var cohort = ConsoleCohort()
        var names = ProjectNames()
        names.note(cohort)
        XCTAssertEqual(names.all, [])
        cohort.macRead = true
        cohort.programs = [
            .init(pid: 1, path: "/x/quillfern/packages/bin/cogletd"),
            .init(pid: 2, path: "/x/marrow-tide-coglet-companion"),
            // No folder that names a project, a helper of this app, and no coglet program.
            .init(pid: 3, path: "/usr/local/bin/cogletd"),
            .init(pid: 4, path: "/x/ownfolder/bin/cogletd", helper: .runtime),
            .init(pid: 5, path: "/x/elsewhere/bin/python3"),
        ]
        cohort.readCloud(.loaded, coglets: [cloud("/user/me/saltmoth/worker"), cloud("/user/me"), cloud("/sys/core/thing")], at: 1)
        names.note(cohort)
        XCTAssertEqual(names.all, ["quillfern", "marrow-tide", "saltmoth"])
        // A Console that was opened again has not read Cogora yet, and a read may fail.
        var again = ConsoleCohort()
        names.note(again)
        again.readCloud(.failed, at: 2)
        names.note(again)
        XCTAssertEqual(names.all, ["quillfern", "marrow-tide", "saltmoth"])
        again.readCloud(.signedOut, at: 3)
        names.note(again)
        XCTAssertEqual(names.all, ["quillfern", "marrow-tide"])
    }

    func testHubAnswerIsRead() throws {
        let reply: [String: Any] = ["kind": "cohort", "hub": "h", "attention": "coglet:a",
            "face": ["coglet": "coglet:f", "present": true],
            "domains": [["domain": "minecraft", "label": "Minecraft", "coglet": "coglet:m", "device": "d", "in_front": true, "pid": 42],
                        ["domain": "minecraft", "coglet": "coglet:again"], ["label": "no name"]]]
        let hub = try XCTUnwrap(ConsoleCohort.hub(from: reply))
        XCTAssertTrue(hub.facePresent)
        XCTAssertEqual(hub.domains, [.init(name: "minecraft", label: "Minecraft", coglet: "coglet:m", inFront: true, pid: 42)])
        XCTAssertNil(ConsoleCohort.hub(from: ["kind": "registered"]))
    }

    func testCloudPageIsReadAndBadRowsAreLeftOut() throws {
        let page = Data("""
        {"coglets":[{"coglet_id":"1","path":"/user/me/a","status":"paused","owner":"user:me","role":"Fixes tests","description":null,
          "links":{"managed_by":"/user/me","revision":"abc","route_targets":["/user/me/b",7],
            "metrics":{"queue_depth":3,"steps_committed":9,"steps_trapped":1,"steps_aborted":2,"total_step_seconds":4,"routed_sent":5}}},
          {"coglet_id":"2","path":"relative"},{"coglet_id":"3","path":"/"},{"path":"/no/id"}],"next_cursor":"c+1"}
        """.utf8)
        let read = try XCTUnwrap(ConsoleCohort.cloudPage(from: page))
        XCTAssertEqual(read.coglets, [.init(id: "1", path: "/user/me/a", status: "paused", owner: "user:me", role: "Fixes tests",
                                            waiting: 3, counts: .init(steps: 9, failed: 3, busySeconds: 4, sent: 5),
                                            revision: "abc", manager: "/user/me", targets: ["/user/me/b"])])
        XCTAssertEqual(read.next, "c+1")
        XCTAssertNil(ConsoleCohort.cloudPage(from: Data("<html>".utf8)))
        XCTAssertEqual(ConsoleCohortReader.page(after: "c+1").absoluteString,
                       "https://cogora.nexus.softmax.com/v1/coglets?links=true&limit=200&cursor=c%2B1")
        XCTAssertEqual(ConsoleCohortReader.page(after: nil).query, "links=true&limit=200")
    }

    func testOnlyTheNumbersCogoraSentAreShown() throws {
        func row(_ name: String, _ metrics: String?) -> String {
            let links = metrics.map { #","links":{"metrics":\#($0)}"# } ?? ""
            return #"{"coglet_id":"\#(name)","path":"/user/me/\#(name)","status":"running"\#(links)}"#
        }
        let rows = [
            row("none", nil),
            row("some", #"{"steps_committed":7,"steps_aborted":2,"total_step_seconds":1.5}"#),
            row("queued", #"{"queue_depth":4,"total_step_seconds":3,"routed_sent":1}"#),
            row("trapped", #"{"steps_trapped":0}"#),
            row("timed", #"{"total_step_seconds":3}"#),
            row("zeros", #"{"queue_depth":0,"steps_committed":0,"steps_trapped":0,"steps_aborted":0,"steps_budget_exceeded":0,"total_step_seconds":0,"routed_sent":0}"#),
        ]
        let page = try XCTUnwrap(ConsoleCohort.cloudPage(from: Data(#"{"coglets":[\#(rows.joined(separator: ","))]}"#.utf8)))
        var cohort = ConsoleCohort()
        cohort.readCloud(.loaded, coglets: page.coglets, at: 2_000)
        let nodes = nodes(snapshot(cohort))
        func check(_ name: String, _ subtitle: String, _ numbers: [String: Any]) {
            let node = nodes["cloud:/user/me/\(name)"]
            let expected = numbers.merging(["owner": "", "code": ""]) { first, _ in first }
            XCTAssertEqual(node?["subtitle"] as? String, subtitle, name)
            XCTAssertEqual(node?["stats"] as? NSDictionary, expected as NSDictionary, name)
        }
        check("none", "running", [:])
        check("some", "running", ["at": 2_000, "steps": 7, "failed": 2, "busySeconds": 1.5])
        // Without steps the page would call the time in steps processor time.
        check("queued", "running · 4 waiting", ["at": 2_000, "waiting": 4, "sent": 1])
        check("trapped", "running", ["at": 2_000, "failed": 0])
        check("timed", "running", [:])
        check("zeros", "running · 0 waiting",
              ["at": 2_000, "waiting": 0, "steps": 0, "failed": 0, "busySeconds": 0, "sent": 0])
    }

    func testOnlyATokenIsTakenFromTheTool() {
        XCTAssertEqual(ConsoleCohortReader.token(printed: Data("aa.b-b.c_c\n".utf8)), "aa.b-b.c_c")
        for bad in ["", "Unable to find token. Please run login.", "a.b", "a..c", "a.b.c\nd"] {
            XCTAssertNil(ConsoleCohortReader.token(printed: Data(bad.utf8)), bad)
        }
    }

    func testCogletProgramsAreRecognizedAndNamedAfterTheirProject() {
        let cases = [("/x/reachy-control/packages/bin/cogletd-darwin-arm64", "reachy-control"),
                     ("/x/mini-hub/target/debug/coglet-hub", "mini-hub"),
                     ("/Applications/Other.app/Contents/Helpers/cogletd", "Other"),
                     ("/x/bin/craftmax-coglet-companion", "craftmax"), ("/bin/cogletd", "cogletd")]
        for (path, label) in cases {
            XCTAssertTrue(ConsoleCohort.isCogletProgram(path), path)
            XCTAssertEqual(ConsoleCohort.programLabel(path), label)
        }
        for path in ["/x/coglet/bin/python3", "/x/coglet-hub/notes", "/x/coglet-router-receiver"] {
            XCTAssertFalse(ConsoleCohort.isCogletProgram(path), path)
        }
    }

    func testProgramsOfOneNameAreToldApartByPid() {
        var cohort = ConsoleCohort()
        func row(_ pid: Int32) -> [String?] {
            let node = nodes(snapshot(cohort))["local.program.\(pid)"]
            return [node?["label"] as? String, node?["segment"] as? String]
        }
        cohort.programs = [.init(pid: 7, path: "/x/reachy/bin/cogletd")]
        XCTAssertEqual(row(7), ["reachy", nil], "a name of its own stays")
        cohort.programs.append(.init(pid: 9, path: "/x/reachy/bin/cogletd"))
        XCTAssertEqual(row(7), ["reachy · pid 7", "reachy·pid7"])
        XCTAssertEqual(row(9), ["reachy · pid 9", "reachy·pid9"])
    }

    func testAProgramNamedLikeAnotherRowIsToldApartByPid() {
        var cohort = ConsoleCohort()
        cohort.hub = .init(face: "coglet:f", facePresent: true, attention: "coglet:a",
                           domains: [.init(name: "minecraft", label: "Minecraft", coglet: "coglet:m", inFront: true, pid: 8)])
        cohort.programs = [.init(pid: 7, path: "/x/Minecraft/bin/cogletd"), .init(pid: 8, path: "/x/Minecraft/bin/cogletd"),
                           .init(pid: 9, path: "/x/Attention/bin/cogletd"), .init(pid: 10, path: "/x/Baby bear/bin/cogletd"),
                           .init(pid: 11, path: "/x/reachy/bin/cogletd")]
        let nodes = nodes(snapshot(cohort))
        func labels(_ ids: [String]) -> [String?] { ids.map { nodes[$0]?["label"] as? String } }
        XCTAssertEqual(labels(["local.program.7", "local.program.9", "local.program.10", "local.program.11"]),
                       ["Minecraft · pid 7", "Attention · pid 9", "Baby bear · pid 10", "reachy"],
                       "spaces do not tell addresses apart")
        XCTAssertEqual(labels(["local.app.minecraft", "local.attention", "local.face"]), ["Minecraft", "Attention", "Babybear"])
        XCTAssertEqual(nodes["local.program.10"]?["segment"] as? String, "Babybear·pid10")
    }

    func testSnapshotHoldsTheWholeCohort() throws {
        var cohort = ConsoleCohort()
        cohort.hub = .init(face: "coglet:f", facePresent: true, attention: "coglet:a",
                           domains: [.init(name: "minecraft", label: "Minecraft", coglet: "coglet:m", inFront: true, pid: 8)])
        cohort.programs = [.init(pid: 7, path: "/x/reachy/bin/cogletd"),
                           .init(pid: 8, path: "/x/craftmax-coglet-companion", use: .init(at: 1_000, cpuSeconds: 2.5, residentBytes: 4096))]
        cohort.cloud = .loaded
        cohort.cloudCoglets = [
            cloud("/user/me/boss"), cloud("/user/me/boss/kid", status: "faulted", manager: "/user/me/boss"),
            cloud("/user/me/lanes/one", status: "created", manager: "/user/me/boss",
                  targets: ["id-/user/me/boss", "/user/me/boss", "/user/else/hidden", "/user/me/lanes/one"]),
        ]
        cohort.cloudCoglets[0].counts = .init(steps: 9, failed: 1, busySeconds: 4, sent: 5)
        cohort.cloudCoglets[0].about = "Leads the lanes."
        cohort.cloudCoglets[1].role = "Fixes tests"
        cohort.cloudCoglets[1].about = "Made by boss."
        cohort.cloudReadAt = 2_000
        let snapshot = snapshot(cohort), nodes = nodes(snapshot)
        func stat(_ id: String, _ key: String) -> Double? { ((nodes[id]?["stats"] as? [String: Any])?[key] as? NSNumber)?.doubleValue }
        XCTAssertEqual(stat("local.app.minecraft", "busySeconds"), 2.5, "of the program that connected it")
        XCTAssertEqual(stat("local.app.minecraft", "rssBytes"), 4096)
        XCTAssertEqual(stat("local.program.7", "pid"), 7)
        XCTAssertNil(stat("local.program.7", "busySeconds"), "what could not be read is not shown as 0")
        XCTAssertEqual(stat("cloud:/user/me/boss", "steps"), 9)
        XCTAssertEqual(stat("cloud:/user/me/boss", "at"), 2_000)
        XCTAssertEqual(nodes["cloud:/user/me/boss"]?["note"] as? String, "Leads the lanes.")
        XCTAssertEqual(nodes["cloud:/user/me/boss"]?["role"] as? String, "", "the page says that nobody stated one")
        XCTAssertEqual(nodes["cloud:/user/me/boss/kid"]?["role"] as? String, "Fixes tests")
        XCTAssertNil(nodes["cloud:/user/me/boss/kid"]?["note"], "it would hide the role")
        XCTAssertEqual(nodes["local.attention"]?["role"] as? String, "Follows which app you are using")
        XCTAssertNil(stat("cloud:/user/me/lanes/one", "steps"))
        XCTAssertEqual(nodes["softmax"]?["subtitle"] as? String, "4 on this Mac · 3 in the cloud")
        XCTAssertEqual(nodes["local.app.minecraft"]?["status"] as? String, "running")
        XCTAssertEqual(nodes["local.program.7"]?["label"] as? String, "reachy")
        XCTAssertNil(nodes["local.program.8"], "Minecraft is already there")
        XCTAssertEqual(nodes["cloud"]?["subtitle"] as? String, "1 of 3 running · /user/me")
        XCTAssertEqual(nodes["cloud:/user/me/boss"]?["kind"] as? String, "group")
        XCTAssertEqual(nodes["cloud:/user/me/boss/kid"]?["status"] as? String, "faulted")
        XCTAssertEqual(nodes["cloud:/user/me/boss/kid"]?["label"] as? String, "kid")
        XCTAssertEqual(nodes["cloud:/user/me/lanes/one"]?["label"] as? String, "lanes/one")
        XCTAssertEqual(nodes["cloud:/user/me/lanes/one"]?["status"] as? String, "stopped")
        let edges = snapshot["edges"] as! [[String: Any]]
        XCTAssertEqual(Set(edges.map { $0["id"] as! String }).count, edges.count)
        for edge in edges {
            XCTAssertNotNil(nodes[edge["source"] as! String]); XCTAssertNotNil(nodes[edge["target"] as! String])
        }
        XCTAssertEqual(edges.compactMap { $0["id"] as? String }.filter { $0.contains("cloud:") }.sorted(),
                       ["data:cloud:/user/me/lanes/one>cloud:/user/me/boss", "policy:cloud:/user/me/boss>cloud:/user/me/lanes/one"])
        XCTAssertEqual(snapshot["cloudSignIn"] as? Bool, false)
    }

    func testTheComputerDomainIsShownAsTheSoftmaxAppAndNotAsInFront() {
        var cohort = ConsoleCohort()
        cohort.hub = .init(face: "coglet:f", facePresent: true, attention: "coglet:a",
                           domains: [.init(name: "computer", label: "computer", coglet: "coglet:c", inFront: true, pid: 8),
                                     .init(name: "minecraft", label: "Minecraft", coglet: "coglet:m", inFront: true, pid: 9)])
        cohort.programs = [.init(pid: 8, path: "/x/Softmax.app/Contents/MacOS/Softmax",
                                 use: .init(at: 1_000, cpuSeconds: 2.5, residentBytes: 4096))]
        let nodes = nodes(snapshot(cohort))
        func text(_ id: String, _ key: String) -> String? { nodes[id]?[key] as? String }
        XCTAssertEqual(text("local.app.computer", "label"), "Softmax app")
        XCTAssertEqual(text("local.app.computer", "role"),
                       "Softmax's own handler for all that no app coglet covers; numbers are the Softmax app's")
        XCTAssertEqual(text("local.app.computer", "subtitle"), "connected")
        XCTAssertEqual((nodes["local.app.computer"]?["stats"] as? [String: Any])?["rssBytes"] as? Double, 4096)
        XCTAssertEqual(text("local.app.minecraft", "label"), "Minecraft")
        XCTAssertEqual(text("local.app.minecraft", "role"), "Coglet of the app domain minecraft")
        XCTAssertEqual(text("local.app.minecraft", "subtitle"), "connected · in front")
    }

    /// Presence and focus are not traffic, and an active wire is drawn as data flowing.
    func testPresenceAndFocusAnimateNoWire() throws {
        var cohort = ConsoleCohort()
        cohort.hub = .init(face: "coglet:f", facePresent: true, attention: "coglet:a",
                           domains: [.init(name: "minecraft", label: "Minecraft", coglet: "coglet:m", inFront: true)])
        cohort.cloud = .loaded
        cohort.cloudCoglets = [cloud("/user/me/a", targets: ["/user/me/b"]), cloud("/user/me/b")]
        let edges = try XCTUnwrap(snapshot(cohort)["edges"] as? [[String: Any]])
        // The app's own wires come first and have short ids; ConsoleWireActivityTests covers them.
        let wires = edges.filter { ($0["id"] as? String)?.contains(">") == true }
        XCTAssertEqual(wires.compactMap { $0["id"] as? String },
                       ["data:sub.hub>local.face", "data:sub.hub>local.attention", "data:sub.hub>local.app.minecraft",
                        "data:cloud:/user/me/a>cloud:/user/me/b"])
        XCTAssertEqual(wires.map { $0["active"] as? Bool }, [false, false, false, false])
    }

    func testAProgramsUseOfThisMacIsRead() throws {
        let first = try XCTUnwrap(ConsoleCohortReader.use(of: getpid()))
        var clock = timespec()
        clock_gettime(CLOCK_PROCESS_CPUTIME_ID, &clock)
        XCTAssertGreaterThan(first.residentBytes, 1_000_000)
        XCTAssertEqual(first.cpuSeconds, Double(clock.tv_sec) + Double(clock.tv_nsec) / 1e9, accuracy: 1)
        XCTAssertNil(ConsoleCohortReader.use(of: -1))
    }

    /// What `programs(of:)` makes of a process list in which every process used as much as its pid says,
    /// by pid: processor seconds, and nil where the use can't be read.
    private func used(_ running: [(Int32, Int32, String)], connected: Set<Int32> = [], unreadable: Set<Int32> = []) -> [Int32: Double?] {
        var tally = ConsoleCohort.Tally()
        let programs = ConsoleCohort.programs(
            of: running.map { .init(pid: $0.0, parent: $0.1, path: $0.2) }, excluding: "/own/", connected: connected,
            at: 1_000, tally: &tally,
            use: { unreadable.contains($0) ? nil : ConsoleCohort.Use(at: 1_000, cpuSeconds: Double($0), residentBytes: Double($0) * 10) })
        for program in programs { XCTAssertEqual(program.use?.residentBytes, program.use.map { $0.cpuSeconds * 10 }) }
        return Dictionary(uniqueKeysWithValues: programs.map { ($0.pid, $0.use?.cpuSeconds) })
    }

    func testAProgramCountsItsWorkersOnce() {
        let tree: [(Int32, Int32, String)] = [(10, 1, "/x/cogletd"), (20, 10, "/x/cogletd-work"), (40, 20, "/x/cogletd-work"),
                                              (80, 10, "/x/python3"), (160, 1, "/x/python3")]
        XCTAssertEqual(used(tree), [10: 70], "workers of workers too, and no other program")
        XCTAssertEqual(used(tree, connected: [20]), [10: 10, 20: 60], "a worker with an app coglet keeps its own")
        XCTAssertEqual(used(tree, connected: [10, 40]), [10: 30, 40: 40])
        XCTAssertEqual(used(tree, unreadable: [20]), [10: 50])
        XCTAssertEqual(used(tree, unreadable: [10]), [10: nil], "its workers alone are not its use")
    }

    func testAConnectedProgramIsMeasuredWhateverItsNameOrPlace() {
        let tree: [(Int32, Int32, String)] = [(10, 1, "/x/python3"), (20, 1, "/own/cogletd"), (30, 1, ""), (40, 1, "/own/cogletd")]
        XCTAssertEqual(used(tree), [:])
        XCTAssertEqual(used(tree, connected: [10, 20, 30, 99]), [10: 10, 20: 20, 30: 30], "99 is not this user's")
        XCTAssertEqual(used(tree, connected: [10], unreadable: [10]), [10: nil])
    }

    func testWorkersInThisAppsBundleCountOnlyForItsOwnAppCoglets() {
        let tree: [(Int32, Int32, String)] = [(10, 1, "/own/cogletd"), (20, 10, "/own/cogletd-work"), (40, 10, "/x/cogletd")]
        XCTAssertEqual(used(tree), [40: 40], "a program from elsewhere keeps its row")
        XCTAssertEqual(used(tree, connected: [10]), [10: 30, 40: 40])
    }

    /// One read of several: parent 10, and under it the workers in `cpu`, which has the processor seconds
    /// of every running process (nil where they can't be read). Gives the processor seconds of each row.
    private func read(_ cpu: [Int32: Double?], connected: Set<Int32> = [], started: [Int32: Double] = [:],
                      at: Double, _ tally: inout ConsoleCohort.Tally) -> [Int32: Double] {
        let running: [ConsoleCohort.Running] = cpu.keys.sorted().map {
            .init(pid: $0, parent: $0 == 10 ? 1 : 10, path: "/x/cogletd", started: started[$0] ?? 0)
        }
        let programs = ConsoleCohort.programs(
            of: running, excluding: "/own/", connected: connected, at: at, tally: &tally,
            use: { pid in (cpu[pid] ?? nil).map { ConsoleCohort.Use(at: at, cpuSeconds: $0, residentBytes: 10) } })
        for program in programs where program.use != nil {
            let readable = cpu.filter { $0.value != nil && ($0.key == program.pid || (program.pid == 10 && !connected.contains($0.key))) }
            XCTAssertEqual(program.use?.residentBytes, Double(readable.count) * 10, "memory is of what runs now")
        }
        return Dictionary(uniqueKeysWithValues: programs.compactMap { program in program.use.map { (program.pid, $0.cpuSeconds) } })
    }

    func testAWorkerThatEndsStaysInItsRowsProcessorTime() {
        var tally = ConsoleCohort.Tally()
        XCTAssertEqual(read([10: 100, 20: 50], at: 1_000, &tally), [10: 150])
        XCTAssertEqual(read([10: 101, 20: 53], at: 3_000, &tally), [10: 154])
        XCTAssertEqual(read([10: 102], at: 5_000, &tally), [10: 155], "it does not fall")
    }

    /// As when a worker's app domain disconnects, or the hub stops answering.
    func testAWorkerThatJoinsItsParentsRowBringsNoEarlierTime() {
        var tally = ConsoleCohort.Tally()
        XCTAssertEqual(read([10: 100, 20: 600], connected: [10, 20], at: 1_000, &tally), [10: 100, 20: 600])
        XCTAssertEqual(read([10: 101, 20: 602], at: 3_000, &tally), [10: 103])
        XCTAssertEqual(read([10: 102, 20: 603], connected: [10, 20], at: 5_000, &tally), [10: 104, 20: 603])
    }

    func testOnlyANewProcessAddsAllItsTime() {
        var tally = ConsoleCohort.Tally()
        XCTAssertEqual(read([10: 100], at: 1_000, &tally), [10: 100])
        XCTAssertEqual(read([10: 100, 20: 3], started: [20: 2_000], at: 3_000, &tally), [10: 103], "started since the last read")
        XCTAssertEqual(read([10: 100, 20: 4, 30: 500], started: [20: 2_000], at: 5_000, &tally), [10: 104], "30 is older")
        XCTAssertEqual(read([10: 100, 20: nil, 30: 501], started: [20: 2_000], at: 7_000, &tally), [10: 105])
        XCTAssertEqual(read([10: 100, 20: 6, 30: 501], started: [20: 2_000], at: 9_000, &tally), [10: 107], "readable again")
        XCTAssertEqual(read([10: 100, 20: 1, 30: 501], started: [20: 10_000], at: 11_000, &tally), [10: 108], "its pid was used again")
        XCTAssertEqual(read([10: nil, 20: 2, 30: 501], started: [20: 10_000], at: 13_000, &tally), [:])
        XCTAssertEqual(read([10: 100, 20: 2, 30: 501], started: [20: 10_000], at: 15_000, &tally), [10: 109])
    }

    /// This app (pid 1000) with its hub (10, which has a worker, 11), its runtime (20), the runtime's
    /// work router (30) and its link to the hub (60); then a program from elsewhere (40) and a helper
    /// that an earlier run of the app left behind (50). Each used as much as its pid says.
    private func helpers(_ tally: inout ConsoleCohort.Tally, running pids: [Int32] = [10, 11, 20, 30, 40, 50, 60],
                         hub: Int32? = 10, connected: Set<Int32> = [],
                         unreadable: Set<Int32> = []) -> [ConsoleCohort.Program] {
        let all: [Int32: (Int32, String)] = [
            10: (1000, "/own/coglet-hub"), 11: (10, "/own/cogletd"), 20: (1000, "/own/cogletd"),
            30: (1000, "/own/coglet-hub"), 40: (1, "/x/reachy/bin/cogletd"), 50: (1, "/own/cogletd"),
            60: (1000, "/own/softmax-hub-link"), 70: (1000, "/own/coglet-browser-host"),
            80: (1000, "/own/coglet-router-receiver"),
        ]
        return ConsoleCohort.programs(
            of: pids.map { .init(pid: $0, parent: all[$0]!.0, path: all[$0]!.1) }, excluding: "/own/",
            connected: connected, app: 1000, hub: hub, at: 1_000, tally: &tally,
            use: { unreadable.contains($0) ? nil : ConsoleCohort.Use(at: 1_000, cpuSeconds: Double($0), residentBytes: Double($0) * 10) })
    }

    private func stats(_ programs: [ConsoleCohort.Program], _ id: String) -> NSDictionary? {
        var cohort = ConsoleCohort()
        cohort.programs = programs
        return nodes(snapshot(cohort))[id]?["stats"] as? NSDictionary
    }

    private func measured(_ pid: Int, _ seconds: Double) -> NSDictionary {
        ["pid": pid, "at": 1_000.0, "busySeconds": seconds, "rssBytes": seconds * 10]
    }

    func testThisAppsHubAndRuntimeShowWhatTheyUse() {
        var tally = ConsoleCohort.Tally()
        let programs = helpers(&tally)
        XCTAssertEqual(stats(programs, "sub.hub"), measured(10, 21), "with its worker")
        XCTAssertEqual(stats(programs, "softmax.runtime"), measured(20, 50), "with its work router")
        XCTAssertNil(stats(programs, "sub.macos"))
        XCTAssertEqual(programs.map(\.pid), [10, 20, 40])
        let counted: [Double] = programs.compactMap { $0.use?.cpuSeconds }
        let each: [Double] = [10, 11, 20, 30, 40]
        XCTAssertEqual(counted.reduce(0, +), each.reduce(0, +), "each once")
        var cohort = ConsoleCohort()
        cohort.programs = programs
        let nodes = nodes(snapshot(cohort))
        XCTAssertEqual((nodes["local"]?["children"] as? [[String: Any]])?.compactMap { $0["id"] as? String },
                       ["local.program.40"])
        XCTAssertEqual(nodes["local.program.40"]?["label"] as? String, "reachy")
        XCTAssertEqual(nodes["local.program.40"]?["stats"] as? NSDictionary, measured(40, 40))
    }

    func testAHelperThatIsNotRunningOrCannotBeReadShowsNothing() {
        var tally = ConsoleCohort.Tally()
        XCTAssertNil(stats([], "sub.hub"))
        XCTAssertNil(stats([], "softmax.runtime"))
        // As with a remote hub: the app runs none, and the work router is no hub of its own.
        let remote = helpers(&tally, running: [20, 30, 40], hub: nil)
        XCTAssertNil(stats(remote, "sub.hub"))
        XCTAssertEqual(stats(remote, "softmax.runtime"), measured(20, 50))
        let unread = helpers(&tally, unreadable: [10, 20])
        XCTAssertNil(stats(unread, "sub.hub"), "its worker alone is not its use")
        XCTAssertNil(stats(unread, "softmax.runtime"))
        XCTAssertNil(stats(helpers(&tally, running: [30, 40], hub: nil), "softmax.runtime"), "no runtime helper")
        let connected = helpers(&tally, connected: [20])
        XCTAssertNil(stats(connected, "softmax.runtime"), "it is on the app coglet's row")
    }

    func testAStoppedHubThatStillRunsIsNotTheRuntimes() {
        var tally = ConsoleCohort.Tally()
        _ = helpers(&tally)
        let programs = helpers(&tally, hub: nil)
        XCTAssertNil(stats(programs, "sub.hub"))
        XCTAssertEqual(stats(programs, "softmax.runtime"), measured(20, 50))
    }

    /// The installed browser runtime starts another helper in the place of `cogletd`.
    func testTheRuntimesBrowserHostIsMeasuredToo() {
        for pid: Int32 in [70, 80] {
            var tally = ConsoleCohort.Tally()
            XCTAssertEqual(stats(helpers(&tally, running: [pid], hub: nil), "softmax.runtime"), measured(Int(pid), Double(pid)))
        }
    }

    func testARemoteHubShowsNothingOfAProcessHere() {
        var tally = ConsoleCohort.Tally()
        var cohort = ConsoleCohort()
        cohort.programs = helpers(&tally)
        XCTAssertNil(cohort.measured(["id": "sub.hub"], remoteHub: true)["stats"])
        XCTAssertNotNil(cohort.measured(["id": "softmax.runtime"], remoteHub: true)["stats"])
    }

    func testDomainsOfOneProgramCountItOnce() {
        var cohort = ConsoleCohort()
        cohort.hub = .init(face: "coglet:f", facePresent: true, attention: "coglet:a",
                           domains: [.init(name: "a", label: "A", coglet: "coglet:a", inFront: false, pid: 8),
                                     .init(name: "b", label: "B", coglet: "coglet:b", inFront: true, pid: 8)])
        cohort.programs = [.init(pid: 8, path: "/x/python3", use: .init(at: 1_000, cpuSeconds: 2.5, residentBytes: 4096))]
        let nodes = nodes(snapshot(cohort))
        func stats(_ id: String) -> [String: Any]? { nodes[id]?["stats"] as? [String: Any] }
        XCTAssertEqual(stats("local.app.a")?["rssBytes"] as? Double, 4096)
        XCTAssertEqual(stats("local.app.a")?["busySeconds"] as? Double, 2.5)
        XCTAssertEqual(stats("local.app.b")?["pid"] as? Int, 8)
        XCTAssertEqual(stats("local.app.b")?.count, 1, "no second count, and no 0")
        XCTAssertNil(nodes["local.program.8"])
    }

    func testAConnectedProgramOfThisMacIsRead() throws {
        let child = Process()
        child.executableURL = URL(fileURLWithPath: "/bin/sleep")
        child.arguments = ["60"]
        try child.run()
        defer { child.terminate(); child.waitUntilExit() }
        let pid = child.processIdentifier
        var tally = ConsoleCohort.Tally()
        let read = ConsoleCohortReader.readPrograms(excluding: "/nowhere/", connected: [pid, 1], tally: &tally)
        let started = try XCTUnwrap(tally.measured.keys.first { $0.pid == pid }).started
        XCTAssertEqual(started, Date().timeIntervalSince1970 * 1000, accuracy: 60_000)
        XCTAssertGreaterThan(try XCTUnwrap(read.first { $0.pid == pid }?.use).residentBytes, 0)
        XCTAssertFalse(read.contains { $0.pid == 1 }, "another user's process is not measured")
        XCTAssertFalse(ConsoleCohortReader.readPrograms(excluding: "/nowhere/", connected: [], tally: &tally).contains { $0.pid == pid })
    }

    func testStatesWithoutACloudListSayWhy() {
        var cohort = ConsoleCohort()
        cohort.cloud = .signedOut
        XCTAssertEqual(snapshot(cohort)["cloudSignIn"] as? Bool, true)
        XCTAssertEqual(nodes(snapshot(cohort))["cloud"]?["subtitle"] as? String, "Sign in to see your coglets on Cogora")
        XCTAssertEqual(nodes(snapshot(cohort))["local"]?["status"] as? String, "unknown")
        cohort.cloud = .failed
        cohort.cloudCoglets = [cloud("/user/me/a")]
        XCTAssertNil(nodes(snapshot(cohort))["cloud:/user/me/a"]?["stats"])
        XCTAssertEqual(nodes(snapshot(cohort))["cloud:/user/me/a"]?["status"] as? String, "unknown", "an old answer is not shown as current")
        XCTAssertEqual(nodes(snapshot(cohort))["cloud:/user/me/a"]?["subtitle"] as? String, "last seen running")
        XCTAssertNil(nodes(ConsoleSnapshotBuilder.build(model: ShellModel(testing: true)))["cloud"])
    }

    /// A Mac paired with a remote hub starts none of its own, so hearing none is no fault there.
    func testTheLocalHubIsMissedOnlyWhereThisMacShouldRunOne() throws {
        let remote = try HubPairing.parse("""
            {"name":"Remote router","hub":"\(String(repeating: "a", count: 64))","addresses":[]}
            """)
        var silent = ConsoleCohort()
        silent.programs = [.init(pid: 7, path: "/x/reachy/bin/cogletd")]
        func local(pairedWith saved: HubPairing?, _ cohort: ConsoleCohort) throws -> [String: Any] {
            let connection = HubConnection(account: HubAccount(store: CohortHubStore(saved: saved)), link: CohortHubLink())
            connection.expectsLocalManagedHub = true
            connection.start()
            defer { connection.stop() }
            XCTAssertEqual(connection.isLocalManaged, saved == nil)
            let model = ShellModel(testing: true, testingHubConnection: connection)
            return try XCTUnwrap(nodes(ConsoleSnapshotBuilder.build(model: model, cohort: cohort))["local"])
        }
        func ids(_ group: [String: Any]) -> [String] {
            (group["children"] as? [[String: Any]] ?? []).compactMap { $0["id"] as? String }
        }

        let unread = try local(pairedWith: remote, silent)
        XCTAssertEqual(unread["subtitle"] as? String, "Reading this Mac…", "nothing is said before the first read")
        XCTAssertEqual(unread["status"] as? String, "unknown")
        silent.macRead = true
        var answering = silent
        answering.hub = .init(face: "coglet:f", facePresent: true, attention: "coglet:a", domains: [])

        let elsewhere = try local(pairedWith: remote, silent)
        XCTAssertEqual(elsewhere["subtitle"] as? String, "This Mac uses a remote hub, so no local one runs here")
        XCTAssertEqual(elsewhere["status"] as? String, "idle")
        XCTAssertEqual(ids(elsewhere), ["local.program.7"])

        let missing = try local(pairedWith: nil, silent)
        XCTAssertEqual(missing["subtitle"] as? String, "Softmax's hub isn't answering")
        XCTAssertEqual(missing["status"] as? String, "unknown")

        for saved in [nil, remote] {
            let heard = try local(pairedWith: saved, answering)
            XCTAssertEqual(heard["subtitle"] as? String, "connected to the hub, and other coglet programs")
            XCTAssertEqual(heard["status"] as? String, "healthy")
            XCTAssertEqual(ids(heard), ["local.face", "local.attention", "local.program.7"])
        }
    }

    func testAHubNotYetAskedIsNotSaidToBeSilent() {
        var cohort = ConsoleCohort()
        var read = nodes(snapshot(cohort))
        XCTAssertEqual(read["local"]?["subtitle"] as? String, "Reading this Mac…")
        XCTAssertEqual(read["local"]?["status"] as? String, "unknown")
        XCTAssertEqual(read["softmax"]?["subtitle"] as? String, "Reading this Mac… · cloud not read", "no count of 0")
        cohort.macRead = true
        read = nodes(snapshot(cohort))
        XCTAssertEqual(read["local"]?["subtitle"] as? String, "Softmax's hub isn't answering")
        XCTAssertEqual(read["local"]?["status"] as? String, "unknown")
        XCTAssertEqual(read["softmax"]?["subtitle"] as? String, "0 on this Mac · cloud not read")
    }

    func testACutCloudListSaysSo() {
        var cohort = ConsoleCohort()
        cohort.macRead = true
        cohort.cloud = .loaded
        cohort.cloudCoglets = [cloud("/user/me/lanes/a"), cloud("/user/me/lanes/b", status: "paused"), cloud("/user/me/c")]
        var read = nodes(snapshot(cohort))
        XCTAssertEqual(read["cloud"]?["subtitle"] as? String, "2 of 3 running · /user/me")
        XCTAssertEqual(read["cloud:/user/me/lanes"]?["subtitle"] as? String, "2 coglets")
        XCTAssertEqual(read["softmax"]?["subtitle"] as? String, "0 on this Mac · 3 in the cloud")
        cohort.cloudHasMore = true
        read = nodes(snapshot(cohort))
        XCTAssertEqual(read["cloud"]?["subtitle"] as? String, "Only the first 3 are shown · 2 of them running · /user/me")
        XCTAssertEqual(read["cloud:/user/me/lanes"]?["subtitle"] as? String, "2 coglets shown")
        XCTAssertEqual(read["softmax"]?["subtitle"] as? String, "0 on this Mac · only the first 3 in the cloud shown")
        cohort.cloud = .failed
        XCTAssertEqual(nodes(snapshot(cohort))["cloud"]?["subtitle"] as? String,
                       "Can't read Cogora now. This is what was there last. Only the first 3 are shown")
    }

    func testOnlyA403IsARefusal() {
        func thrown(_ status: Int) -> ConsoleCohortReader.CloudError? {
            do { _ = try ConsoleCohortReader.answer(status: status, data: Data("<html>".utf8)) }
            catch { return error as? ConsoleCohortReader.CloudError }
            return nil
        }
        XCTAssertEqual(thrown(403), .refused)
        for status in [302, 401] { XCTAssertEqual(thrown(status), .signedOut, "\(status)") }
        for status in [0, 200, 404, 500] { XCTAssertEqual(thrown(status), .failed, "\(status)") }
        XCTAssertNoThrow(try ConsoleCohortReader.answer(status: 200, data: Data(#"{"coglets":[]}"#.utf8)))
    }

    func testARefusalIsSaidWithAndWithoutAnOlderList() {
        let sentence = "Cogora did not allow this account to list coglets"
        var cohort = ConsoleCohort()
        cohort.readCloud(.refused, at: 1_000)
        XCTAssertNil(cohort.cloudReadAt, "a refusal is no read of the list")
        var read = nodes(snapshot(cohort))
        XCTAssertEqual(read["cloud"]?["subtitle"] as? String, sentence)
        XCTAssertEqual(read["cloud"]?["status"] as? String, "attention")
        XCTAssertEqual(read["softmax"]?["subtitle"] as? String, "Reading this Mac… · cloud not read")
        XCTAssertEqual(snapshot(cohort)["cloudSignIn"] as? Bool, false, "signing in again grants nothing")

        cohort.readCloud(.loaded, coglets: [cloud("/user/me/a")], at: Date().timeIntervalSince1970 * 1000)
        let readAt = cohort.cloudReadAt
        cohort.readCloud(.refused, at: 1_000)
        XCTAssertEqual(cohort.cloudReadAt, readAt)
        read = nodes(snapshot(cohort))
        let subtitle = read["cloud"]?["subtitle"] as? String ?? ""
        XCTAssertTrue(subtitle.hasPrefix("\(sentence). This is what was there "), subtitle)
        XCTAssertEqual(read["cloud:/user/me/a"]?["status"] as? String, "unknown")
        XCTAssertNil(read["cloud:/user/me/a"]?["stats"])
        XCTAssertEqual(snapshot(cohort)["cloudSignIn"] as? Bool, false)

        cohort.readCloud(.signedOut, at: 1_000)
        XCTAssertTrue(cohort.cloudCoglets.isEmpty, "without a sign-in no list is kept")
    }

    func testAnOlderCloudListSaysFromWhen() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.locale = Locale(identifier: "en_GB")
        calendar.timeZone = try XCTUnwrap(TimeZone(secondsFromGMT: 0))
        func date(_ day: Int, _ hour: Int, _ minute: Int) throws -> Date {
            try XCTUnwrap(calendar.date(from: DateComponents(year: 2026, month: 3, day: day, hour: hour, minute: minute)))
        }
        var cohort = ConsoleCohort()
        let read = try date(4, 14, 5), sameDay = try date(4, 23, 59), nextDay = try date(5, 0, 1)
        cohort.readCloud(.loaded, coglets: [cloud("/user/me/a")], at: read.timeIntervalSince1970 * 1000)
        cohort.readCloud(.failed, at: 1_000)
        func subtitle(_ now: Date) -> String? {
            cohort.projection(remoteHub: false, now: now, calendar: calendar).groups.last?["subtitle"] as? String
        }
        XCTAssertEqual(subtitle(sameDay), "Can't read Cogora now. This is what was there at 14:05")
        XCTAssertEqual(subtitle(nextDay), "Can't read Cogora now. This is what was there on 4 Mar 2026 at 14:05")
        cohort.cloud = .refused
        XCTAssertEqual(subtitle(sameDay),
                       "Cogora did not allow this account to list coglets. This is what was there at 14:05")
    }

    func testTheCloudListIsCutOnlyWhereThereIsMore() async throws {
        let most = ConsoleCohort.mostCloudCoglets
        /// Reads `total` coglets in pages of 200.
        func read(_ total: Int) async throws -> (coglets: [ConsoleCohort.CloudCoglet], hasMore: Bool) {
            try await ConsoleCohortReader.list { cursor in
                let from = cursor.flatMap { Int($0) } ?? 0, to = min(total, from + 200)
                let coglets = (from..<to).map { ConsoleCohort.CloudCoglet(id: "\($0)", path: "/user/me/\($0)", status: "running") }
                return (coglets, to < total ? "\(to)" : nil)
            }
        }
        for (total, shown, hasMore) in [(0, 0, false), (201, 201, false), (most, most, false),
                                        (most + 1, most, true), (most + 400, most, true)] {
            let list = try await read(total)
            XCTAssertEqual(list.coglets.count, shown, "\(total)")
            XCTAssertEqual(list.hasMore, hasMore, "\(total)")
        }
    }

    func testTheHubIsAskedOverItsSocket() async throws {
        let root = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("cc-" + UUID().uuidString.prefix(8))
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: root) }
        XCTAssertNil(ConsoleCohortReader.readHub(root: root), "no hub, no answer")
        let listener = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        defer { close(listener) }
        var address = sockaddr_un()
        address.sun_family = sa_family_t(AF_UNIX)
        let path = root.appendingPathComponent("domains.sock").path
        withUnsafeMutableBytes(of: &address.sun_path) { $0.copyBytes(from: Array(path.utf8)) }
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.bind(listener, $0, socklen_t(MemoryLayout<sockaddr_un>.size)) }
        }
        XCTAssertEqual(bound, 0)
        XCTAssertEqual(Darwin.listen(listener, 1), 0)
        // A reader that never connects fails the test instead of blocking it.
        XCTAssertEqual(fcntl(listener, F_SETFL, O_NONBLOCK), 0)
        let asked = Task.detached { () -> String? in
            var ready = pollfd(fd: listener, events: Int16(POLLIN), revents: 0)
            guard Darwin.poll(&ready, 1, 5_000) == 1 else { return nil }
            let peer = Darwin.accept(listener, nil, nil)
            guard peer >= 0 else { return nil }
            defer { close(peer) }
            _ = fcntl(peer, F_SETFL, 0)
            let question = try ComputerDomainBridge.read(fd: peer, deadline: Date().addingTimeInterval(5))
            try ComputerDomainBridge.write(["kind": "cohort", "attention": "coglet:a", "domains": [] as [Any],
                                            "face": ["coglet": "coglet:f", "present": false] as [String: Any]], fd: peer)
            return question.count == 1 ? question["kind"] as? String : nil
        }
        let hub = await Task.detached { ConsoleCohortReader.readHub(root: root) }.value
        let question = try await asked.value
        XCTAssertEqual(question, "cohort")
        XCTAssertEqual(hub, .init(face: "coglet:f", facePresent: false, attention: "coglet:a", domains: []))
    }
}
