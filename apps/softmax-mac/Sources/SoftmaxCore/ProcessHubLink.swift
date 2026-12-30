import Foundation
import CoreFoundation
import FaceMac
#if canImport(Darwin)
import Darwin
#else
import Glibc
#endif

/// Bundled real-iroh transport. Secrets only cross anonymous pipes.
@MainActor
public final class ProcessHubLink: HubLink, RealtimeHubLink, ConversationHubLink {
<<<<<<< 444a89a7efeac84060de013ad2a3ae5c0a047c9a
    public var conversationSupported: Bool { ((1...7).contains(conversationVersion) || conversationVersion == 10) }
=======
    public var conversationSupported: Bool { (1...9).contains(conversationVersion) }
>>>>>>> f3596a878017bdc858f5e52b768f0d90d108a8ed
    public var conversationImagesSupported: Bool { conversationVersion >= 7 }
    public var domainUpdatesSupported: Bool { conversationVersion >= 4 }
    nonisolated static func isValidCompanionDomain(_ domain: String) -> Bool {
        guard (1...64).contains(domain.utf8.count),
              domain != "computer", domain != "face", domain != "attention" else { return false }
        return domain.utf8.allSatisfy { (97...122).contains($0) || (48...57).contains($0) || $0 == 45 }
    }
    nonisolated static func decodeStrictInt(_ value: Any?) -> Int? {
        guard let number = value as? NSNumber,
              CFGetTypeID(number) != CFBooleanGetTypeID(),
              !CFNumberIsFloatType(number) else { return nil }
        return Int(exactly: number)
    }
    nonisolated static func decodeBadge(_ value: Any) -> HubPresenceBadge? {
        guard let fields = value as? [String: Any], fields.count == 2,
              let symbol = fields["symbol"] as? String, (1...2).contains(symbol.utf8.count),
              symbol.utf8.allSatisfy({ (65...90).contains($0) || (48...57).contains($0) }),
              let label = fields["label"] as? String, (1...64).contains(label.count),
              label.unicodeScalars.allSatisfy({ $0 == " " || (!CharacterSet.controlCharacters.contains($0) && !CharacterSet.whitespacesAndNewlines.contains($0)) }) else { return nil }
        return HubPresenceBadge(symbol: symbol, label: label)
    }
    nonisolated static func isValidID(_ id: String) -> Bool {
        (1...128).contains(id.utf8.count) && id.utf8.allSatisfy {
            (97...122).contains($0) || (65...90).contains($0) || (48...57).contains($0) || $0 == 45 || $0 == 95
        }
    }
    nonisolated static func decodeUnread(_ value: Any) -> [HubUnreadUpdate]? {
        guard let list = value as? [[String: Any]], (1...16).contains(list.count) else { return nil }
        var items: [HubUnreadUpdate] = []
        for fields in list {
            guard fields.count == 2, let id = fields["id"] as? String, isValidID(id),
                  !items.contains(where: { $0.id == id }),
                  let text = fields["text"] as? String, (1...512).contains(text.utf8.count),
                  !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  !text.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) else { return nil }
            items.append(HubUnreadUpdate(id: id, text: text))
        }
        return items
    }
    public var onConversation: ((HubConversationEvent) -> Void)?
    private var activeTurn: String?
    private var conversationVersion = 0
    private var latestForeground: ForegroundSnapshot?
    private var latestReplyAudio: Bool?
    private var retiredTurns: [String] = []
    private func retireTurn(_ id: String) {
        guard !retiredTurns.contains(id) else { return }
        if retiredTurns.count == 16 { retiredTurns.removeFirst() }
        retiredTurns.append(id)
    }
    private let executable: URL
    private var process: Process?
    private var input: FileHandle?
    private var output: FileHandle?
    private var reader: Task<Void, Never>?
    private var callback: ((HubLinkEvent) -> Void)?
    private var generation: UInt64 = 0
    private struct TokenRequest {
        let route: VoiceRoute
        let continuation: CheckedContinuation<EphemeralRealtimeToken, any Error>
        let timeout: Task<Void, Never>
    }
    private var tokenRequests: [String: TokenRequest] = [:]
    public init(executable: URL) { self.executable = executable }
    // Kept internal for a deterministic descriptor-lifetime test.
    nonisolated static func readerDescriptor(for handle: FileHandle) throws -> Int32 {
        // Duplicate after spawning so the child cannot inherit this descriptor.
        // Only the detached reader closes it; stop() owns the original handle.
        let descriptor = fcntl(handle.fileDescriptor, F_DUPFD_CLOEXEC, 0)
        guard descriptor != -1 else { throw HubError.unavailable }
        return descriptor
    }
    public func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {
        stop()
        guard key.count == 32 else { throw HubError.identity }
        let child = Process(), stdin = Pipe(), stdout = Pipe()
        #if canImport(Darwin)
        // A helper can close stdin before a command. Suppress SIGPIPE only on
        // this descriptor, preserving the application's global signal policy.
        guard fcntl(stdin.fileHandleForWriting.fileDescriptor, F_SETNOSIGPIPE, 1) != -1 else {
            throw HubError.unavailable
        }
        #endif
        child.executableURL = executable
        child.arguments = []
        child.standardInput = stdin; child.standardOutput = stdout
        child.standardError = FileHandle.nullDevice
        let current = generation
        callback = event
        child.terminationHandler = { [weak self] _ in
            Task { @MainActor in self?.deliver(.failed, generation: current) }
        }
        try child.run()
        process = child; input = stdin.fileHandleForWriting; output = stdout.fileHandleForReading
        let descriptor: Int32
        do { descriptor = try Self.readerDescriptor(for: stdout.fileHandleForReading) }
        catch { stop(); throw HubError.unavailable }
        reader = Task.detached { [weak self] in
            defer { close(descriptor) }
            do {
                var pending = Data()
                var buffer = [UInt8](repeating: 0, count: 4096)
                while !Task.isCancelled {
                    // read(2) returns currently available bytes from a pipe; a
                    // Foundation fill-to-count read can stall a short ready frame.
                    let count = buffer.withUnsafeMutableBytes { bytes in
                        read(descriptor, bytes.baseAddress!, bytes.count)
                    }
                    if count < 0 {
                        if errno == EINTR { continue }
                        throw HubError.unavailable
                    }
                    if count == 0 { break }
                    pending.append(contentsOf: buffer.prefix(count))
                    // The limit is per line, without its newline: one read may
                    // hold the end of a long line and the start of the next.
                    while let newline = pending.firstIndex(of: 10) {
                        let line = pending[..<newline]
                        guard line.count <= 192 * 1024 else { throw HubError.unavailable }
                        let data = Data(line)
                        pending.removeSubrange(...newline)
                        await self?.deliverLine(data, generation: current)
                    }
                    // Only an unterminated line is left; it must not grow forever.
                    guard pending.count <= 192 * 1024 else { throw HubError.unavailable }
                    if pending.count > 16384, await self?.allowsLargePresenceLine() != true {
                        throw HubError.unavailable
                    }
                }
            } catch { /* Input and parse errors must not disclose secrets. */ }
            await self?.deliver(.failed, generation: current)
        }
        do {
            try send(["key": key.map { String(format: "%02x", $0) }.joined()])
            // Seed every helper generation before ready can trigger connect/turns.
            if let latestForeground { try foregroundChanged(latestForeground) }
            if let latestReplyAudio { try replyModeChanged(audio: latestReplyAudio) }
        }
        catch { stop(); throw HubError.unavailable }
    }
    private func allowsLargePresenceLine() -> Bool { conversationVersion == 9 }
    private func deliverLine(_ data: Data, generation current: UInt64) {
        guard current == generation, process != nil else { return }
        guard let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else {
            deliver(.failed, generation: current); return
        }
        if let response = object["realtime_token"] as? [String: Any], let id = response["id"] as? String {
            guard let pending = tokenRequests[id] else { return }
            let token = try? RealtimeTokenReceipt.decode(response, route: pending.route)
            finishToken(id: id, result: token.map(Result.success) ?? .failure(HubError.unavailable))
            return
        }
        let isPlace = object["type"] as? String == "place_presence"
        guard data.count <= 16384 || (isPlace && conversationVersion == 9) else {
            deliver(.failed, generation: current); return
        }
        if isPlace || object["type"] as? String == "presence_update" {
            guard isPlace ? conversationVersion == 9 : conversationVersion < 9 else { return }
            let places: [HubPlace]?
            if isPlace {
                guard let parsed = Self.decodePlaces(object) else {
                    onConversation?(.placePresence(places: [], pendingUpdates: [])); return
                }
                places = parsed
            } else { places = nil }
            guard conversationVersion >= 3,
                  let revision = object["revision"] as? UInt64,
                  let activeApp = isPlace ? "computer" : object["active_app"] as? String, activeApp.utf8.count <= 256 else { return }
            var badge: HubPresenceBadge?
            if let value = object["badge"], !(value is NSNull) {
                guard let parsed = Self.decodeBadge(value) else { return }
                badge = parsed
            }
            var pendingUpdates: [HubPendingDomainUpdate] = []
            if let rawPending = object["pending_updates"], !(rawPending is NSNull) {
                guard conversationVersion >= 4,
                      let list = rawPending as? [[String: Any]], list.count <= 8 else { return }
                var seen = Set<String>()
                pendingUpdates.reserveCapacity(list.count)
                for entry in list {
                    var items: [HubUnreadUpdate] = []
                    if let rawItems = entry["items"] {
                        guard conversationVersion >= 6, let parsed = Self.decodeUnread(rawItems) else { return }
                        items = parsed
                    }
                    guard entry.count == (entry["items"] == nil ? 3 : 4),
                          let domain = entry["domain"] as? String, Self.isValidCompanionDomain(domain),
                          seen.insert(domain).inserted,
                          let rawBadge = entry["badge"], let itemBadge = Self.decodeBadge(rawBadge),
                          let count = Self.decodeStrictInt(entry["count"]),
                          (1...256).contains(count), items.count <= count else { return }
                    pendingUpdates.append(HubPendingDomainUpdate(domain: domain, badge: itemBadge, count: count, items: items))
                }
            }
            if let places { onConversation?(.placePresence(places: places, pendingUpdates: pendingUpdates)) }
            else { onConversation?(.presenceUpdate(revision: revision, activeApp: activeApp, badge: badge, pendingUpdates: pendingUpdates)) }
            return
        }
        if let type = object["type"] as? String {
            guard let turn = object["turn_id"] as? String else { return }
            let opening: Bool
            switch type {
            case "speech_audio": opening = (object["chunk"] as? UInt64) == 0 && (object["seq"] as? UInt64) == 0
            case "speech_reply", "speech_caption": opening = (object["chunk"] as? UInt64) == 0
            case "face_mood": opening = true
            default: opening = false
            }
            // Hub-initiated (proactive) turns open on v2 when nothing is active.
            if activeTurn == nil, conversationVersion >= 2, opening, !retiredTurns.contains(turn) { activeTurn = turn }
            if turn != activeTurn, opening, conversationVersion >= 2, !retiredTurns.contains(turn) {
                // Busy: tell the hub, so it keeps the update instead of counting it as delivered.
                retireTurn(turn)
                try? send(["type": "conversation_cancel", "turn_id": turn])
            }
            guard turn == activeTurn else { return }
            var terminal = false
            switch type {
            case "speech_reply":
                guard let text = object["text"] as? String, !text.isEmpty, text.utf8.count <= 4096,
                      let chunk = object["chunk"] as? UInt64, chunk < 64,
                      let final = object["final_chunk"] as? Bool else { failConversation(); return }
                onConversation?(.speech(turn: turn, text: text, chunk: chunk, final: final))
                terminal = final && conversationVersion >= 2
            case "speech_caption":
                guard conversationVersion >= 5,
                      let text = object["text"] as? String, !text.isEmpty, text.utf8.count <= 4096,
                      let chunk = object["chunk"] as? UInt64, chunk < 64 else { failConversation(); return }
                onConversation?(.caption(turn: turn, text: text, chunk: chunk))
            case "speech_audio":
                guard conversationVersion >= 2,
                      let chunk = object["chunk"] as? UInt64, chunk < 64,
                      let seq = object["seq"] as? UInt64, seq < 4096,
                      let b64 = object["pcm"] as? String, b64.utf8.count <= 6400,
                      let data = Data(base64Encoded: b64), data.count <= 4800, data.count % 2 == 0,
                      let finalAudio = object["final_audio"] as? Bool,
                      let final = object["final_chunk"] as? Bool, !final || finalAudio,
                      !data.isEmpty || (seq > 0 && finalAudio) else { failConversation(); return }
                var samples = [Float](); samples.reserveCapacity(data.count / 2)
                data.withUnsafeBytes { raw in
                    for i in stride(from: 0, to: data.count, by: 2) {
                        let v = Int16(littleEndian: raw.loadUnaligned(fromByteOffset: i, as: Int16.self))
                        samples.append(Float(v) / 32768)
                    }
                }
                let frames = samples.isEmpty ? [] : [PCMFrame(samples: samples, sampleRate: 24000, timestamp: 0)]
                onConversation?(.audio(turn: turn, chunk: chunk, seq: seq, frames: frames, finalAudio: finalAudio, final: final))
                terminal = finalAudio && final
            case "turn_done":
                guard conversationVersion >= 2 else { failConversation(); return }
                onConversation?(.turnDone(turn: turn)); terminal = true
            case "conversation_error":
                failConversation(); return
            case "face_mood":
                guard let name = object["name"] as? String, name.utf8.count <= 64,
                      let intensity = object["intensity"] as? Int, (0...1000).contains(intensity),
                      let duration = object["duration_ms"] as? Int, (0...60000).contains(duration) else { failConversation(); return }
                onConversation?(.mood(turn: turn, name: name, intensity: intensity, durationMS: duration))
            default: failConversation()
            }
            if terminal, activeTurn == turn { retireTurn(turn); activeTurn = nil }
            return
        }
        let event: HubLinkEvent
        switch object["state"] as? String {
        case "ready":
            guard let device = object["device"] as? String, HubPairing.isHex(device) else { deliver(.failed, generation: current); return }
            event = .ready(device: device)
<<<<<<< 444a89a7efeac84060de013ad2a3ae5c0a047c9a
        case "connected": conversationVersion = (object["conversation_version"] as? Int).flatMap { ((1...7).contains($0) || $0 == 10) ? $0 : nil } ?? 0; event = .connected
=======
        case "connected": conversationVersion = (object["conversation_version"] as? Int).flatMap { (1...9).contains($0) ? $0 : nil } ?? 0; event = .connected
>>>>>>> f3596a878017bdc858f5e52b768f0d90d108a8ed
        case "offline": event = .offline
        default: event = .failed
        }
        if case .offline = event {
            conversationVersion = 0; failConversation()
            for id in Array(tokenRequests.keys) { finishToken(id: id, result: .failure(HubError.unavailable)) }
        }
        deliver(event, generation: current)
    }
    public func mintRealtimeToken(route: VoiceRoute) async throws -> EphemeralRealtimeToken {
        guard route == .openaiRealtime || route == .geminiLive, process != nil, tokenRequests.count < 4 else { throw HubError.unavailable }
        let id = UUID().uuidString.lowercased()
        return try await withTaskCancellationHandler {
            try Task.checkCancellation()
            return try await withCheckedThrowingContinuation { continuation in
                let timeout = Task { [weak self] in
                    do { try await Task.sleep(for: .seconds(10)) } catch { return }
                    self?.finishToken(id: id, result: .failure(HubError.unavailable))
                }
                tokenRequests[id] = TokenRequest(route: route, continuation: continuation, timeout: timeout)
                do { try send(["realtime_token": ["id": id, "route": route.rawValue]]) }
                catch { finishToken(id: id, result: .failure(HubError.unavailable)) }
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.finishToken(id: id, result: .failure(CancellationError())) }
        }
    }
    private func finishToken(id: String, result: Result<EphemeralRealtimeToken, any Error>) {
        guard let request = tokenRequests.removeValue(forKey: id) else { return }
        request.timeout.cancel(); request.continuation.resume(with: result)
    }
    private func deliver(_ event: HubLinkEvent, generation current: UInt64) {
        guard current == generation, process != nil else { return }
        callback?(event)
        if case .failed = event { stop() }
    }
    private func send(_ object: [String: Any]) throws {
        guard let input else { throw HubError.unavailable }
        var data = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
        data.append(10)
        guard data.count <= (object["type"] as? String == "conversation_image_turn" ? 192 * 1024 : 16384) else { throw HubError.pairing }
        do { try input.write(contentsOf: data) } catch { throw HubError.unavailable }
    }
    public func connect(_ pairing: HubPairing) throws {
        var command: [String: Any] = ["hub": pairing.hub, "addresses": pairing.addresses]
        if let relay = pairing.relay { command["relay"] = relay }
        if let invite = pairing.invite { command["invite"] = invite }
        try send(command)
    }
    private func failConversation() {
        let old = activeTurn; activeTurn = nil
        if let old { onConversation?(.failed(turn: old)) }
    }
    public func foregroundChanged(_ snapshot: ForegroundSnapshot) throws {
        latestForeground = snapshot
        try send(["type": "foreground_changed", "seq": snapshot.seq,
                  "app_bundle_id": snapshot.appBundleID, "app_name": snapshot.appName,
                  "executable_name": snapshot.executableName])
    }
    public func replyModeChanged(audio: Bool) throws {
        latestReplyAudio = audio
        try send(["type": "reply_mode", "audio": audio])
    }
    public func conversationTurn(text: String, turnID: String, source: ConversationSource) throws {
        try conversationTurn(text: text, turnID: turnID, source: source, focusSeq: nil)
    }
    public func conversationTurn(text: String, turnID: String, source: ConversationSource, focusSeq: UInt64?) throws {
        guard conversationSupported, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              text.utf8.count <= 4096, UUID(uuidString: turnID) != nil else { throw HubError.unavailable }
        if let old = activeTurn { try conversationCancel(turnID: old) }
        activeTurn = turnID
        var command: [String: Any] = ["type": "conversation_turn", "text": text, "turn_id": turnID, "source": source.rawValue]
        if conversationVersion >= 3, let focusSeq { command["focus_seq"] = focusSeq }
        do { try send(command) }
        catch { failConversation(); throw error }
    }
    public func conversationImageTurn(text: String, turnID: String, image: ConversationImage) throws {
        guard conversationImagesSupported, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              text.utf8.count <= 4096, UUID(uuidString: turnID) != nil else { throw HubError.unavailable }
        if let old = activeTurn { try conversationCancel(turnID: old) }
        activeTurn = turnID
        do { try send(["type": "conversation_image_turn", "text": text, "turn_id": turnID, "image": image.wire]) }
        catch { failConversation(); throw error }
    }
    public func consumeDomainUpdates(domain: String, turnID: String) throws {
        guard domainUpdatesSupported, Self.isValidCompanionDomain(domain),
              UUID(uuidString: turnID) != nil else { throw HubError.unavailable }
        if let old = activeTurn { try conversationCancel(turnID: old) }
        activeTurn = turnID
        do { try send(["type": "consume_domain_updates", "domain": domain, "turn_id": turnID]) }
        catch { failConversation(); throw error }
    }
    public func dismissDomainUpdates(domain: String, ids: [String]) throws {
        guard conversationVersion >= 6, Self.isValidCompanionDomain(domain), (1...16).contains(ids.count),
              Set(ids).count == ids.count, ids.allSatisfy(Self.isValidID) else { throw HubError.unavailable }
        try send(["type": "dismiss_domain_updates", "domain": domain, "ids": ids])
    }
    public func conversationCancel(turnID: String) throws {
        // v2: the helper always forwards a cancel, so rejecting or barging in on a proactive turn
        // aborts upstream TTS even when the turn was never user-initiated.
        if conversationSupported, UUID(uuidString: turnID) != nil {
            retireTurn(turnID)
            if activeTurn == turnID { activeTurn = nil }
            try send(["type": "conversation_cancel", "turn_id": turnID])
            return
        }
        guard activeTurn == turnID else { return }
        activeTurn = nil
        try send(["type": "conversation_cancel", "turn_id": turnID])
    }
    /// Close only the current QUIC connection; retain endpoint identity for recovery.
    public func disconnect() throws { conversationVersion = 0; failConversation(); try send([:]) }
    public func stop() {
        generation &+= 1
        conversationVersion = 0; failConversation()
        for id in Array(tokenRequests.keys) { finishToken(id: id, result: .failure(HubError.unavailable)) }
        callback = nil; reader?.cancel(); reader = nil
        try? input?.close(); input = nil
        if let process {
            process.terminationHandler = nil
            if process.isRunning { process.terminate() }
        }
        process = nil
        try? output?.close(); output = nil
    }
}
