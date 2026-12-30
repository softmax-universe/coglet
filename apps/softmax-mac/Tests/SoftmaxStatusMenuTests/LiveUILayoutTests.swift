import AppKit
import WebKit
import SwiftUI
import XCTest
import SoftmaxCore
@testable import Softmax

@MainActor final class LiveUILayoutTests: XCTestCase {
    func testSettingsTextSizeScalesOpenProductionSurfaceWithoutReload() async throws {
        _ = NSApplication.shared
        let suite = "LiveUILayoutTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defaults.set(1.0, forKey: "textScale")
        defaults.set("Light", forKey: "appearance")
        defer { defaults.removePersistentDomain(forName: suite) }
        let session = LiveUISession(ui: DisplayLiveUI(html: """
            <style>button,input{font:inherit;max-width:100%}button{padding:8px}</style>
            <p id="copy">Interactive text</p>
            <input id="draft" aria-label="Draft" value="initial">
            <div style="height:260px"></div>
            <button id="go">Send</button>
            <script>
            const marker = Math.random().toString(36);
            document.querySelector('#draft').value = 'unsent edit';
            let clicks = 0;
            document.querySelector('#go').onclick = () => clicks++;
            const luminance = color => {
              const rgb = color.match(/[\\d.]+/g).slice(0,3).map(Number).map(v => {
                v /= 255; return v <= .04045 ? v / 12.92 : ((v + .055) / 1.055) ** 2.4;
              });
              return rgb[0]*.2126 + rgb[1]*.7152 + rgb[2]*.0722;
            };
            setInterval(() => {
              if (softmax.state.count !== 7) return;
              const draft = document.querySelector('#draft');
              draft.scrollIntoView({block:'center'});
              const d = draft.getBoundingClientRect();
              const draftReachable = d.left >= 0 && d.right <= innerWidth && d.top >= 0 && d.bottom <= innerHeight
                && document.elementFromPoint(d.left+d.width/2,d.top+d.height/2) === draft;
              const button = document.querySelector('#go');
              // CSSOM scrolling can round a fractional zoomed edge past the
              // viewport. Center the control, as for the draft, before hit testing.
              button.scrollIntoView({block:'center'});
              const b = button.getBoundingClientRect();
              const range = document.createRange();
              range.selectNodeContents(document.querySelector('#copy'));
              const t = range.getBoundingClientRect();
              const style = getComputedStyle(document.body);
              const foreground = luminance(style.color), background = luminance(style.backgroundColor);
              const reachable = b.left >= 0 && b.right <= innerWidth && b.top >= 0 && b.bottom <= innerHeight
                && document.elementFromPoint(b.left+b.width/2,b.top+b.height/2) === button;
              if (clicks === 0 && reachable) button.click();
              softmax.emit('layout', {marker, count:softmax.state.count,
                draft:document.querySelector('#draft').value, clicks, reachable, draftReachable,
                textHeight:t.height, buttonWidth:b.width, buttonHeight:b.height,
                horizontalOverflow:document.documentElement.scrollWidth > innerWidth,
                contrast:(Math.max(foreground,background)+.05)/(Math.min(foreground,background)+.05),
                background});
            }, 200);
            </script>
            """, state: try DisplayUIState(["count": 7])))
        var report: [String: Any] = [:]
        var reports = 0
        session.configure { event in
            XCTAssertEqual(event.name, "layout")
            report = event.payload.object
            reports += 1
        }
        let host = SoftmaxHostingView(rootView: SoftmaxWindowRoot {
            LiveUISurfaceView(session: session)
        }.defaultAppStorage(defaults))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 320, height: 240),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.orderFront(nil)
        defer { session.release(); window.contentView = nil; window.close() }
        var web: WKWebView?
        for _ in 0..<100 {
            if let existing = session.webView, reports > 0 { web = existing; break }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        let view = try XCTUnwrap(web)
        let marker = try XCTUnwrap(report["marker"] as? String)
        // Also retain a parent-document marker: neither document may be replaced.
        _ = try await view.evaluateJavaScript("window.layoutMarker = 'same-document'")
        for appearance in ["Light", "Dark"] {
            defaults.set(appearance, forKey: "appearance")
            var previousText = 0.0, previousWidth = 0.0, previousHeight = 0.0
            for scale in [1.0, 1.3, 1.6] {
                defaults.set(scale, forKey: "textScale")
                let priorReports = reports
                var settled = false
                for _ in 0..<100 {
                    let dark = (report["background"] as? Double ?? 1) < 0.5
                    if abs(view.pageZoom - scale) < 0.001 && reports >= priorReports + 2
                        && dark == (appearance == "Dark") { settled = true; break }
                    try await Task.sleep(nanoseconds: 50_000_000)
                }
                XCTAssertTrue(settled, "Settings must update the existing representable")
                XCTAssertTrue(session.webView === view)
                XCTAssertEqual(report["marker"] as? String, marker)
                XCTAssertEqual(report["count"] as? Int, 7)
                XCTAssertEqual(report["draft"] as? String, "unsent edit")
                XCTAssertEqual(report["clicks"] as? Int, 1)
                XCTAssertEqual(report["reachable"] as? Bool, true)
                XCTAssertEqual(report["draftReachable"] as? Bool, true)
                XCTAssertEqual(report["horizontalOverflow"] as? Bool, false)
                let parentMarker = try await view.evaluateJavaScript("window.layoutMarker")
                XCTAssertEqual(parentMarker as? String, "same-document")
                // DOM rects are CSS pixels; pageZoom maps them to rendered AppKit
                // points. Check both glyph bounds and control bounds, not just zoom.
                let text = try XCTUnwrap(report["textHeight"] as? Double) * view.pageZoom
                let width = try XCTUnwrap(report["buttonWidth"] as? Double) * view.pageZoom
                let height = try XCTUnwrap(report["buttonHeight"] as? Double) * view.pageZoom
                XCTAssertGreaterThan(text, previousText)
                XCTAssertGreaterThan(width, previousWidth)
                XCTAssertGreaterThan(height, previousHeight)
                if scale == 1 {
                    XCTAssertGreaterThanOrEqual(try XCTUnwrap(report["contrast"] as? Double), 4.5)
                }
                previousText = text; previousWidth = width; previousHeight = height
            }
        }
    }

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
