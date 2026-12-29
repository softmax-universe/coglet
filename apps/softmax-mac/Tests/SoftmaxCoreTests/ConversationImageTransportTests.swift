import Foundation
import XCTest
@testable import SoftmaxCore

@MainActor
private final class ImageTransportLink: ConversationHubLink {
    let conversationSupported = true
    var conversationImagesSupported = false
    var onConversation: ((HubConversationEvent) -> Void)?
    func start(key: Data, event: @escaping (HubLinkEvent) -> Void) throws {}
    func connect(_ pairing: HubPairing) throws {}
    func stop() {}
    func conversationTurn(text: String, turnID: String, source: ConversationSource) throws {}
    func conversationCancel(turnID: String) throws {}
}

final class ConversationImageTransportTests: XCTestCase {
    @MainActor
    func testLegacyTransportNeverDropsImageSilently() throws {
        let link = ImageTransportLink()
        let image = try ConversationImage(type: "image/png", bytes: Data([137,80,78,71,13,10,26,10]))
        XCTAssertFalse(link.conversationImagesSupported)
        XCTAssertThrowsError(try link.conversationImageTurn(text: "look", turnID: UUID().uuidString, image: image))
    }
}
