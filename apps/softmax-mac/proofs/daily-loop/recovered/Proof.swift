import Foundation
import Darwin
import SoftmaxRuntime
import CogletTypes
import CogletSurface
final class UnavailableOwner: ExtensionSurfaceHandler, Sendable {
 let namespacePrefix: String; let readOperations: Set<String> = []; let actionOperations: Set<String> = []; let eventOperations: Set<String> = []; let exclusiveResource: String? = nil
 init(_ n: String) { namespacePrefix=n }
 func captureReadSnapshot(owner: String) async throws -> [String: CBORValue] { [:] }
 func performAction(operation: String, args: CBORValue, owner: String, actionID: String) async throws -> CBORValue { throw ExtensionSurfaceFailure.unavailable }
 func attachEvents(_ emit: (@Sendable (String, CBORValue) -> Void)?) async {}
 func acquireResource(owner: String) async throws {}
 func releaseResource(owner: String) async {}
}
func text(_ v: CBORValue?) -> String? { if case .text(let s)? = v { return s }; return nil }
func id() -> String { UUID().uuidString.replacingOccurrences(of:"-",with:"").lowercased() }
@main struct Proof {
 @MainActor static func main() async {
  setbuf(stdout,nil)
  let host=RuntimeHost()
  host.installScreenSurface(UnavailableOwner("screen."));host.installOverlaySurface(UnavailableOwner("overlay."))
  var session: String?; var results:[String:RuntimeAction]=[:];var unexpected=0
  var provider=id()
  host.onAction={ a in
   switch a.capability {
   case "speech.session_open": session=text(a.arguments["session"]); print("SIMULATED_SESSION_OPEN",session != nil);host.complete(a)
   case "speech.work_result":
    if a.speechProviderGeneration == provider,let call=text(a.arguments["call"]) { results[call]=a;print("WORK_RESULT",text(a.arguments["status"]) ?? "missing");host.complete(a) } else {print("UNBOUND_RESULT");host.complete(a,error:"not_found")}
   case "speech.session_close":host.complete(a)
   default:unexpected += 1;print("REFUSED_NATIVE_ACTION",a.capability);host.complete(a,error:"unavailable")
   }
  }
  await host.start();print("START",String(describing:host.state),host.errorMessage ?? "")
  if host.state != .running { await host.restart();print("EXPLICIT_RESTART",String(describing:host.state),host.errorMessage ?? "") }
  guard host.state == .running else { await host.stop();exit(2) }
  func wait(_ seconds:Double,_ done:()->Bool) async -> Bool {
   let until=ProcessInfo.processInfo.systemUptime+seconds
   while ProcessInfo.processInfo.systemUptime < until {
    await host.poll();if done() {return true};if host.state != .running {print("FAULT",host.errorMessage ?? "");return false};try? await Task.sleep(nanoseconds:40_000_000)
   };return false
  }
  func round(_ name:String,_ arguments:CBORValue,_ marker:String?) async -> Bool {
   session=nil;let g=host.generation
   let started=await host.submitSpeechObservation(kind:"speech.start",payload:.record([("utterance",.text(id())),("position_ms",.unsigned(0))]),providerGeneration:provider,generation:g)
   guard started,await wait(8,{session != nil}),let s=session else {print("SESSION_FAILED",name);return false}
   await host.poll()
   let call=id()
   let submitted=await host.submitSpeechObservation(kind:"speech.tool_call",payload:.record([("session",.text(s)),("call",.text(call)),("name",.text(name)),("arguments",arguments)]),providerGeneration:provider,generation:g)
   print("SUBMITTED",name,submitted)
   guard submitted,await wait(35,{results[call] != nil}),let a=results[call] else {print("RESULT_TIMEOUT",name);return false}
   await host.poll()
   let success=text(a.arguments["status"]) == "succeeded"
   let value=String(describing:a.arguments["value"])
   let found=marker.map{value.contains($0)} ?? true
   print("VERIFIED",name,"succeeded",success,"expected_content",found)
   return success && found
  }
  let marker="steelpart2run17"+id()
  let remember=await round("remember",.record([("note",.text("Synthetic acceptance note: "+marker))]),nil)
  let recall=remember ? await round("recall",.record([("query",.text(marker))]),marker) : false
  let ask=recall ? await round("ask",.record([("question",.text("Reply exactly SILENT_PROOF_OK. This is a synthetic connectivity check; do not access private memory."))]),"SILENT_PROOF_OK") : false
  print("ROUNDTRIPS",remember,recall,ask)
  var durable=false
  if remember && recall && ask {
   // Only kill the exact helper belonging to this RuntimeHost.
   if let pid=await host.helperPIDForTesting() { print("KILL_OWN_HELPER",pid);Darwin.kill(pid,SIGKILL);_ = await wait(5,{host.state != .running}) }
   await host.restart();provider=id();print("CRASH_RESTART",String(describing:host.state))
   if host.state == .running {durable=await round("recall",.record([("query",.text(marker))]),marker)}
  }
  await host.stop();print("FINAL","durable",durable,"unexpected_native",unexpected,"state",String(describing:host.state))
  exit(remember && recall && ask && durable && unexpected == 0 ? 0:3)
 }
}
