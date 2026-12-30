import AppKit
import WebKit
import SwiftUI
import XCTest
import SoftmaxCore
@testable import Softmax

@MainActor final class LiveUILayoutTests: XCTestCase {
    func testCallerFramesCannotAddressNativeHandler() async throws {
        _ = NSApplication.shared
        let session = LiveUISession(ui: DisplayLiveUI(html: """
            <script>
            let tested = false;
            addEventListener('softmax:state', () => {
              if (softmax.state.version === 2) { softmax.emit('updated'); return; }
              if (tested) return;
              tested = true;
              const child = document.createElement('iframe');
              document.body.appendChild(child);
              let exposed = 0, attempts = 0;
              for (const realm of [window, child.contentWindow]) {
                let bridge;
                try { bridge = realm.webkit?.messageHandlers?.liveUI; } catch {}
                if (bridge) exposed++;
                for (let i = 0; i < 1000; i++) {
                  attempts++;
                  try {
                    // Attempt direct calls, not the bounded parent relay. Alternate
                    // ordinary and oversized payloads, also in an initial empty realm.
                    realm.webkit.messageHandlers.liveUI.postMessage({event:'bypass',
                      payload: i % 2 ? {s:'x'.repeat(100000)} : {i}});
                  } catch {}
                }
              }
              softmax.emit('probed', {exposed, attempts});
            });
            </script>
            """, state: try DisplayUIState(["version": 1])))
        defer { session.release() }
        let probed = expectation(description: "direct handler probes complete")
        let updated = expectation(description: "isolated-world state RPC works")
        session.configure { event in
            switch event.name {
            case "probed":
                XCTAssertEqual(event.payload.object["exposed"] as? Int, 0)
                XCTAssertEqual(event.payload.object["attempts"] as? Int, 2000)
                probed.fulfill()
            case "updated": updated.fulfill()
            default: XCTFail("Direct message escaped the isolated world")
            }
        }
        let web = session.makeWebView()
        await fulfillment(of: [probed], timeout: 5)
        // Count callbacks at handler entry, including rejected subframe messages:
        // downstream validation alone must not make this regression pass.
        XCTAssertEqual(session.receivedMessageCount, 2) // readiness + bounded probe report
        XCTAssertTrue(session.update(try DisplayUIState(["version": 2])))
        await fulfillment(of: [updated], timeout: 5)
        XCTAssertEqual(session.receivedMessageCount, 3)
        XCTAssertTrue(session.webView === web)
        let pageHandler = try await web.evaluateJavaScript("typeof window.webkit?.messageHandlers?.liveUI")
        XCTAssertEqual(pageHandler as? String, "undefined")
    }

    func testOrdinaryAndOversizedFloodKeepsUpdatesWorking() async throws {
        _ = NSApplication.shared
        let session = LiveUISession(ui: DisplayLiveUI(html: """
            <script>
            let started = false;
            addEventListener('softmax:state', () => {
              if (softmax.state.version === 2) { softmax.emit('updated'); return; }
              if (started) return;
              started = true;
              for (let i = 0; i < 1000; i++) softmax.emit('oversized', {s:'x'.repeat(5000)});
              for (let i = 0; i < 1000; i++) softmax.emit('flood', {i});
              setTimeout(() => softmax.emit('drained'), 1500);
            });
            </script>
            """, state: try DisplayUIState(["version": 1])))
        defer { session.release() }
        let drained = expectation(description: "flood drained and event budget recovered")
        let updated = expectation(description: "state RPC still works after event flood")
        var ordinaryEvents = 0
        session.configure { event in
            switch event.name {
            case "flood": ordinaryEvents += 1
            case "drained": drained.fulfill()
            case "updated": updated.fulfill()
            default: XCTFail("Oversized payload reached native event consumer")
            }
        }
        let web = session.makeWebView()
        await fulfillment(of: [drained], timeout: 5)
        XCTAssertLessThanOrEqual(ordinaryEvents, 20)
        XCTAssertTrue(session.update(try DisplayUIState(["version": 2])))
        await fulfillment(of: [updated], timeout: 5)
        XCTAssertTrue(session.webView === web)
    }

    func testReadinessFloodOnlyDeliversInitialStateAndExplicitUpdates() async throws {
        _ = NSApplication.shared
        let session = LiveUISession(ui: DisplayLiveUI(html: """
            <script>
            let deliveries = 0;
            addEventListener('softmax:state', () => {
              deliveries++;
              if (deliveries === 1) {
                for (let i = 0; i < 1000; i++) parent.postMessage({ready:true}, '*');
                softmax.emit('drained');
              }
              if (softmax.state.version === 2) softmax.emit('updated', {deliveries});
            });
            </script>
            """, state: try DisplayUIState(["version": 1])))
        defer { session.release() }
        let drained = expectation(description: "readiness flood drained through parent relay")
        let updated = expectation(description: "explicit update still reaches the existing page")
        session.configure { event in
            switch event.name {
            case "drained": drained.fulfill()
            case "updated":
                XCTAssertEqual(event.payload.object["deliveries"] as? Int, 2)
                updated.fulfill()
            default: XCTFail("Unexpected event: \(event.name)")
            }
        }
        let web = session.makeWebView()
        await fulfillment(of: [drained], timeout: 5)
        // All earlier child postMessages precede drained; the relay must discard
        // duplicate readiness before invoking the native message handler.
        XCTAssertTrue(session.update(try DisplayUIState(["version": 2])))
        await fulfillment(of: [updated], timeout: 5)
        XCTAssertTrue(session.webView === web)
    }

    func testDataImagesLoadWhileRemoteImagesStayBlocked() async throws {
        _ = NSApplication.shared
        let session = LiveUISession(ui: DisplayLiveUI(html: """
            <script>
            let width=null, failed=false, blocked=false, sent=false;
            const report=()=>{
              if(!sent && width!==null && failed && blocked){sent=true; softmax.emit('images',{width});}
            };
            addEventListener('securitypolicyviolation',e=>{
              if(e.violatedDirective==='img-src'){blocked=true; report();}
            });
            const local=new Image();
            local.onload=()=>{width=local.naturalWidth; report();};
            local.onerror=()=>{width=0; report();};
            local.src='data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7';
            const remote=new Image();
            remote.onload=()=>softmax.emit('leak');
            remote.onerror=()=>{failed=true; report();};
            remote.src='https://example.invalid/image.png';
            </script>
            """, state: try DisplayUIState([:])))
        defer { session.release() }
        let reported = expectation(description: "data image loads and remote image is blocked")
        session.configure { event in
            XCTAssertEqual(event.name, "images")
            XCTAssertEqual(event.payload.object["width"] as? Int, 1)
            reported.fulfill()
        }
        _ = session.makeWebView()
        await fulfillment(of: [reported], timeout: 5)
    }

    func testResponsiveGeometrySandboxAndNoReloadUpdates() async throws {
        _ = NSApplication.shared
        let state = try DisplayUIState(["count": 1])
        let session = LiveUISession(ui: DisplayLiveUI(html: """
            <button id="go" onclick="softmax.emit('click',{count:softmax.state.count})">Send</button>
            <svg width="2000" height="20"></svg><canvas width="2000"></canvas>
            <script>window.loadMarker=42;</script>
            """, state: state))
        let web = session.makeWebView()
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = web
        defer { session.release(); window.contentView = nil; window.close() }
        XCTAssertFalse(web.configuration.websiteDataStore.isPersistent)
        // Wait for the real sandboxed frame, not just the parent navigation.
        let ready = expectation(description: "sandbox emits click after state update")
        session.configure { event in
            XCTAssertEqual(event.name, "click")
            XCTAssertEqual(event.payload.object["count"] as? Int, 7)
            ready.fulfill()
        }
        // Caller HTML exercises the bridge from inside the opaque frame.
        // The parent must not be able to access its document.
        var loaded = false
        for _ in 0..<100 {
            if let result = try? await web.evaluateJavaScript("document.querySelector('iframe') !== null"),
               result as? Bool == true { loaded = true; break }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        XCTAssertTrue(loaded)
        let geometry = try await web.evaluateJavaScript("""
            (()=>{const f=document.querySelector('iframe');return {
              sandbox:f.getAttribute('sandbox'), width:f.getBoundingClientRect().width,
              height:f.getBoundingClientRect().height, isolated:f.contentDocument===null};})()
            """) as? [String: Any]
        XCTAssertEqual(geometry?["sandbox"] as? String, "allow-scripts")
        XCTAssertEqual(geometry?["isolated"] as? Bool, true)
        XCTAssertEqual(geometry?["width"] as? Double ?? 0, 320, accuracy: 1)
        XCTAssertEqual(geometry?["height"] as? Double ?? 0, 240, accuracy: 1)
        // A listener in the supplied HTML produces the native assertion below.
        // Use a second session with its listener installed before the update arrives.
        session.release()
        let interactive = LiveUISession(ui: DisplayLiveUI(html: """
            <script>
            window.marker=42;
            addEventListener('softmax:state',()=>{
              if(softmax.state.count===7 && window.marker===42) softmax.emit('click',{count:7});
            });
            </script>
            """, state: state))
        defer { interactive.release() }
        interactive.configure { event in
            XCTAssertEqual(event.payload.object["count"] as? Int, 7); ready.fulfill()
        }
        window.contentView = interactive.makeWebView()
        XCTAssertTrue(interactive.update(try DisplayUIState(["count": 7])))
        await fulfillment(of: [ready], timeout: 5)
        interactive.release()
        XCTAssertFalse(interactive.update(state))
        XCTAssertNil(interactive.webView)
    }
}
