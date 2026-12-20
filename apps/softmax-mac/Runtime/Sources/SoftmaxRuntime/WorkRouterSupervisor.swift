import Foundation
import Darwin
import struct SoftmaxAppSurface.FaceWorkProvisioning

struct WorkRouterConfig {
    let hubStateDir: URL
    let routerBindingURL: URL
    let hubExecutable: URL
    let peering: [String: Any]
    let lifetimeS: UInt64
    let grantTTLUS: UInt64
    // Legacy on-disk field remains validated for compatibility, but is never
    // used to restart a router. Only the current inherited helper sample is.
    let runtimeEpochAtStartUS: UInt64

    static func validatePrivateFile(_ url: URL, modeMask: mode_t = 0o077) throws {
        var st = stat()
        guard lstat(url.path, &st) == 0 else { throw NSError(domain: "SoftmaxRuntime", code: 1, userInfo: [NSLocalizedDescriptionKey: "Missing router file"]) }
        guard (st.st_mode & S_IFMT) == S_IFREG, st.st_uid == getuid(), (st.st_mode & modeMask) == 0 else {
            throw NSError(domain: "SoftmaxRuntime", code: 1, userInfo: [NSLocalizedDescriptionKey: "Router file must be private regular file owned by current user"])
        }
    }

    static func validatePrivateDir(_ url: URL) throws {
        var st = stat()
        guard lstat(url.path, &st) == 0 else { throw NSError(domain: "SoftmaxRuntime", code: 1, userInfo: [NSLocalizedDescriptionKey: "Missing hub state directory"]) }
        guard (st.st_mode & S_IFMT) == S_IFDIR, st.st_uid == getuid(), (st.st_mode & 0o077) == 0 else {
            throw NSError(domain: "SoftmaxRuntime", code: 1, userInfo: [NSLocalizedDescriptionKey: "Hub state directory must be 0700 non-symlink owned by current user"])
        }
    }

    static func executable() throws -> URL {
        #if COGLET_RUNTIME_TEST_HOOKS
        if let path = ProcessInfo.processInfo.environment["COGLET_HUB_HELPER"], !path.isEmpty {
            let url = URL(fileURLWithPath: path)
            guard FileManager.default.isExecutableFile(atPath: url.path) else {
                throw NSError(domain: "SoftmaxRuntime", code: 1, userInfo: [NSLocalizedDescriptionKey: "Configured COGLET_HUB_HELPER missing"])
            }
            return url
        }
        #endif
        let bundled = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/coglet-hub")
        guard FileManager.default.isExecutableFile(atPath: bundled.path) else {
            throw NSError(domain: "SoftmaxRuntime", code: 1, userInfo: [NSLocalizedDescriptionKey: "Bundled coglet-hub helper missing"])
        }
        return bundled
    }

    static func loadIfInstalled(root: URL, work: FaceWorkProvisioning, cogletID: String, speechIdentity: String) throws -> WorkRouterConfig? {
        let bindingURL = root.appendingPathComponent("router_binding.json")
        let configURL = root.appendingPathComponent("work_router.json")
        let fm = FileManager.default
        guard fm.fileExists(atPath: bindingURL.path), fm.fileExists(atPath: configURL.path) else {
            return nil
        }
        try validatePrivateFile(bindingURL)
        try validatePrivateFile(configURL)

        guard let bindingData = try? Data(contentsOf: bindingURL),
              let bindingObj = try? JSONSerialization.jsonObject(with: bindingData) as? [String: Any],
              let surface = bindingObj["surface"] as? String,
              surface == work.routerSource,
              surface != speechIdentity,
              bindingObj["permitted_coglets"] as? [String] == [cogletID] else {
            throw NSError(domain: "SoftmaxRuntime", code: 1, userInfo: [NSLocalizedDescriptionKey: "Invalid router_binding.json for configured Face work"])
        }

        let hubExe = try executable()
        let configData = try Data(contentsOf: configURL)
        guard let cfg = try JSONSerialization.jsonObject(with: configData) as? [String: Any] else {
            throw NSError(domain: "SoftmaxRuntime", code: 1, userInfo: [NSLocalizedDescriptionKey: "Invalid work_router.json"])
        }
        let allowedKeys: Set<String> = ["hub_state_dir", "peering", "lifetime_s", "grant_ttl_us", "runtime_epoch_at_start_us"]
        let requiredKeys: Set<String> = ["hub_state_dir", "peering", "lifetime_s", "grant_ttl_us"]
        guard requiredKeys.isSubset(of: Set(cfg.keys)), Set(cfg.keys).isSubset(of: allowedKeys),
              let stateDirPath = cfg["hub_state_dir"] as? String, stateDirPath.hasPrefix("/"),
              let peering = cfg["peering"] as? [String: Any],
              let links = peering["links"] as? [[String: Any]], !links.isEmpty,
              let lifetimeS = strictUInt64(cfg["lifetime_s"]),
              let grantTTLUS = strictUInt64(cfg["grant_ttl_us"]) else {
            throw NSError(domain: "SoftmaxRuntime", code: 1, userInfo: [NSLocalizedDescriptionKey: "Invalid work_router.json schema"])
        }
        guard (1...86_400).contains(lifetimeS), grantTTLUS > 0, grantTTLUS <= lifetimeS * 1_000_000 else {
            throw NSError(domain: "SoftmaxRuntime", code: 1, userInfo: [NSLocalizedDescriptionKey: "Invalid work_router lifetime or grant TTL"])
        }
        let runtimeEpochStart: UInt64
        if let rawEpoch = cfg["runtime_epoch_at_start_us"] {
            guard let epoch = strictUInt64(rawEpoch), epoch > 0 else {
                throw NSError(domain: "SoftmaxRuntime", code: 1, userInfo: [NSLocalizedDescriptionKey: "Invalid runtime_epoch_at_start_us"])
            }
            runtimeEpochStart = epoch
        } else {
            runtimeEpochStart = 1
        }
        let hubStateDir = URL(fileURLWithPath: stateDirPath)
        try validatePrivateDir(hubStateDir)

        return WorkRouterConfig(
            hubStateDir: hubStateDir,
            routerBindingURL: bindingURL,
            hubExecutable: hubExe,
            peering: peering,
            lifetimeS: lifetimeS,
            grantTTLUS: grantTTLUS,
            runtimeEpochAtStartUS: runtimeEpochStart
        )
    }

    #if COGLET_RUNTIME_TEST_HOOKS
    func applyingPeerClock(_ sample: RuntimePeerClockSample, origin: RuntimeWorkClockMapping) throws -> WorkRouterConfig {
        var next = peering
        guard var drive = next["drive"] as? [String: Any],
              var peers = drive["peers"] as? [String: [String: Any]],
              peers.count == 1, var peer = peers[sample.peer] else {
            throw HostFailure("Peer clock does not match the configured proof peer")
        }
        peer["receiver_clock_offset"] = try sample.conservativeOffset(origin: origin, now: runtimeContinuousMicros())
        peers[sample.peer] = peer; drive["peers"] = peers; next["drive"] = drive
        return WorkRouterConfig(hubStateDir: hubStateDir, routerBindingURL: routerBindingURL,
            hubExecutable: hubExecutable, peering: next, lifetimeS: lifetimeS,
            grantTTLUS: grantTTLUS, runtimeEpochAtStartUS: runtimeEpochAtStartUS)
    }
    #endif

    func buildServeConfigJSON(work: FaceWorkProvisioning, cogletID: String, routerSocket: URL,
                             runtimeClock: RuntimeWorkClockMapping, workClockRelay: Bool = false) throws -> Data {
        guard runtimeClock.runtimeUS > 0 else { throw HostFailure("Runtime clock mapping is not active") }
        var peeringConfig = peering
        // Never accept a persisted fd/source claim; only this launch installs it.
        peeringConfig.removeValue(forKey: "work_clock")
        if workClockRelay { peeringConfig["work_clock"] = ["fd": 4, "coglet": cogletID] }
        if var drive = peeringConfig["drive"] as? [String: Any] {
            // Fresh single-lifetime drive epoch; never reuse a prior epoch.
            drive["epoch"] = UUID().uuidString.replacingOccurrences(of: "-", with: "").lowercased()
            drive["initial_logical_us"] = runtimeClock.runtimeUS
            drive["runtime_continuous_at_sample_us"] = runtimeClock.continuousUS
            peeringConfig["drive"] = drive
        }
        let adapterStartUS = max(1, DispatchTime.now().uptimeNanoseconds / 1_000)
        let workAdapter: [String: Any] = [
            "role": "Origin",
            "surface": work.routerSource,
            "coglet": cogletID,
            "socket": routerSocket.path,
            "runtime_uid": UInt64(getuid()),
            "adapter_clock_at_start_us": adapterStartUS,
            "grant_expires_us": adapterStartUS + grantTTLUS,
            "runtime_epoch_at_start_us": runtimeClock.runtimeUS,
            "runtime_continuous_at_sample_us": runtimeClock.continuousUS,
            "lifetime_s": lifetimeS,
        ]
        return try JSONSerialization.data(
            withJSONObject: ["peering": peeringConfig, "work_adapter": workAdapter],
            options: [.sortedKeys]
        )
    }

    private static func strictUInt64(_ raw: Any?) -> UInt64? {
        guard let num = raw as? NSNumber else { return nil }
        guard CFGetTypeID(num) != CFBooleanGetTypeID(), !CFNumberIsFloatType(num as CFNumber) else { return nil }
        guard num.doubleValue >= 0 else { return nil }
        return num.uint64Value
    }
}
