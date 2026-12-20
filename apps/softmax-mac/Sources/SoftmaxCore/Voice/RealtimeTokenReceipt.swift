import Foundation
import CoreFoundation

@MainActor public protocol RealtimeHubLink: AnyObject {
    func mintRealtimeToken(route: VoiceRoute) async throws -> EphemeralRealtimeToken
}

/// Decodes only an ephemeral receipt. No provider credentials or error bodies
/// are logged, persisted, or accepted as arbitrary network destinations.
public enum RealtimeTokenReceipt {
    public static func endpoint(_ raw: String, route: VoiceRoute) -> URL? {
        guard let url = URL(string: raw), let c = URLComponents(url: url, resolvingAgainstBaseURL: false),
              c.scheme == "wss", c.user == nil, c.password == nil, c.fragment == nil,
              c.port == nil || c.port == 443 else { return nil }
        switch route {
        case .openaiRealtime:
            guard c.host == "api.openai.com", c.path == "/v1/realtime" else { return nil }
            let items = c.queryItems
            let accepted = c.query == nil
                || items == [URLQueryItem(name: "intent", value: "transcription")]
                || (items?.count == 1 && items?[0].name == "model" && !(items?[0].value ?? "").isEmpty)
            guard accepted else { return nil }
        case .geminiLive:
            guard c.host == "generativelanguage.googleapis.com",
                  ["v1alpha", "v1beta"].contains(where: {
                      c.path == "/ws/google.ai.generativelanguage.\($0).GenerativeService.BidiGenerateContentConstrained"
                  }),
                  c.query == nil else { return nil }
        default: return nil
        }
        return url
    }
    public static func decode(_ object: [String: Any], route: VoiceRoute, now: Date = Date()) throws -> EphemeralRealtimeToken {
        guard object["error"] == nil, object["route"] as? String == route.rawValue,
              let token = object["token"] as? String, !token.isEmpty, token.utf8.count <= 8192,
              let model = object["model"] as? String, !model.isEmpty, model.utf8.count <= 256,
              let url = object["url"] as? String, endpoint(url, route: route) != nil,
              let expires = object["expires_at"] as? NSNumber,
              CFGetTypeID(expires) != CFBooleanGetTypeID(),
              expires.doubleValue.isFinite, expires.doubleValue.rounded(.down) == expires.doubleValue,
              expires.doubleValue > now.timeIntervalSince1970,
              expires.doubleValue <= now.timeIntervalSince1970 + 600 else { throw URLError(.badServerResponse) }
        return EphemeralRealtimeToken(route: route, token: token,
            expiresAt: Date(timeIntervalSince1970: expires.doubleValue), model: model, url: url)
    }
}
