import AppKit
import Darwin
import WebKit
import XCTest
import SoftmaxCore
@testable import Softmax

@MainActor final class LiveUIWebRTCTests: XCTestCase {
    func testEmptyIframeCannotSendSTUN() async throws {
        _ = NSApplication.shared
        let receiver = socket(AF_INET, SOCK_DGRAM, 0)
        XCTAssertGreaterThanOrEqual(receiver, 0)
        guard receiver >= 0 else { return }
        defer { Darwin.close(receiver) }
        var address = sockaddr_in()
        address.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        address.sin_family = sa_family_t(AF_INET)
        address.sin_addr.s_addr = inet_addr("127.0.0.1")
        let bound = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.bind(receiver, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        XCTAssertEqual(bound, 0)
        guard bound == 0 else { return }
        var length = socklen_t(MemoryLayout<sockaddr_in>.size)
        let named = withUnsafeMutablePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { getsockname(receiver, $0, &length) }
        }
        XCTAssertEqual(named, 0)
        guard named == 0 else { return }
        let nonblocking = fcntl(receiver, F_SETFL, O_NONBLOCK)
        XCTAssertNotEqual(nonblocking, -1)
        guard nonblocking != -1 else { return }
        // Positive control: prove the observation socket can receive a datagram.
        let sender = socket(AF_INET, SOCK_DGRAM, 0)
        XCTAssertGreaterThanOrEqual(sender, 0)
        guard sender >= 0 else { return }
        defer { Darwin.close(sender) }
        var byte: UInt8 = 42
        let sent = withUnsafePointer(to: &address) { target in
            target.withMemoryRebound(to: sockaddr.self, capacity: 1) { target in
                sendto(sender, &byte, 1, 0, target, length)
            }
        }
        XCTAssertEqual(sent, 1)
        guard sent == 1 else { return }
        // UDP delivery need not finish before sendto returns. Wait for the
        // positive control before draining it; otherwise its late arrival is
        // misreported as WebRTC traffic by the final no-network assertion.
        var readiness = pollfd(fd: receiver, events: Int16(POLLIN), revents: 0)
        let ready = poll(&readiness, 1, 5_000)
        XCTAssertEqual(ready, 1, "Positive-control datagram must become readable")
        guard ready == 1 else { return } // A failed fixture is not a privacy result.
        XCTAssertEqual(recv(receiver, &byte, 1, 0), 1)
        XCTAssertEqual(byte, 42)
        let drained = recv(receiver, &byte, 1, 0)
        let drainedErrno = errno
        XCTAssertEqual(drained, -1, "Positive control must be fully drained")
        XCTAssertEqual(drainedErrno, EAGAIN)

        let session = LiveUISession(ui: DisplayLiveUI(html: """
            <body><script>
            (async () => {
              const frame = document.createElement('iframe');
              document.body.append(frame);
              // No navigation: access the fresh initial about:blank realm immediately.
              const realm = frame.contentWindow;
              let available = false, attempted = false, checked = 0, denied = 0;
              for (const name of ['RTCPeerConnection', 'webkitRTCPeerConnection']) {
                // Inherited sandbox flags can give the nested blank document a
                // different opaque origin. That denial must not abort the report.
                checked++;
                let Peer;
                try { Peer = realm[name]; }
                catch (error) {
                  if (error.name !== 'SecurityError') throw error;
                  denied++;
                  continue;
                }
                if (typeof Peer !== 'function') continue;
                available = true;
                try {
                  const pc = new Peer({iceServers:[{urls:'stun:127.0.0.1:\(UInt16(bigEndian: address.sin_port))'}]});
                  window.keepPeer = pc;
                  pc.createDataChannel('probe');
                  attempted = true;
                  await pc.setLocalDescription(await pc.createOffer());
                } catch (_) {}
              }
              softmax.emit('rtc_probe', {available, attempted, checked, denied, fresh:realm !== window});
            })();
            </script>
            """, state: try DisplayUIState([:])))
        defer { session.release() }
        let probe = expectation(description: "fresh realm WebRTC probe completed")
        session.configure { event in
            XCTAssertEqual(event.name, "rtc_probe")
            XCTAssertEqual(event.payload.object["checked"] as? Int, 2)
            XCTAssertNotNil(event.payload.object["denied"] as? Int)
            XCTAssertEqual(event.payload.object["fresh"] as? Bool, true)
            XCTAssertEqual(event.payload.object["available"] as? Bool, false)
            XCTAssertEqual(event.payload.object["attempted"] as? Bool, false)
            probe.fulfill()
        }
        let web = session.makeWebView()
        XCTAssertTrue(web.configuration.defaultWebpagePreferences.isLockdownModeEnabled)
        await fulfillment(of: [probe], timeout: 5)
        // Give ICE gathering time to send if engine-level denial regresses.
        try await Task.sleep(nanoseconds: 1_000_000_000)
        let received = recv(receiver, &byte, 1, 0)
        let receiveErrno = errno // Capture before XCTest can make another system call.
        XCTAssertEqual(received, -1, "No STUN datagram may reach loopback")
        XCTAssertEqual(receiveErrno, EAGAIN)
    }
}
