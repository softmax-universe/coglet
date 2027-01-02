import AppKit
import SoftmaxCore

/// Numbered tags on a screenshot, matching an Accessibility snapshot, so that a model can aim by id.
enum MacOSElementTags {
    static let maxTags = 60
    private static let inputRoles: Set<String> = ["AXTextField", "AXTextArea", "AXComboBox", "AXCheckBox",
                                                  "AXRadioButton", "AXLink", "AXMenuBarItem"]

    struct Tag: Equatable {
        let node: AXElementNode
        /// In picture pixels, top-left origin.
        let frame: CGRect
    }

    /// `area` is the captured part of the screen in global points, top-left origin.
    static func tags(_ nodes: [AXElementNode], area: CGRect, picture: CGSize) -> [Tag] {
        guard area.width > 0, area.height > 0 else { return [] }
        let sx = picture.width / area.width, sy = picture.height / area.height
        return Array(nodes.compactMap { node -> Tag? in
            guard node.enabled, !node.actions.isEmpty || inputRoles.contains(node.role), let frame = node.frame,
                  frame.width >= 4, frame.height >= 4,
                  area.contains(CGPoint(x: frame.midX, y: frame.midY)) else { return nil }
            return Tag(node: node, frame: CGRect(x: (frame.minX - area.minX) * sx, y: (frame.minY - area.minY) * sy,
                                                 width: frame.width * sx, height: frame.height * sy))
        }.prefix(maxTags))
    }

    /// `e3.17` is tagged 17.
    static func number(_ id: String) -> String { String(id.split(separator: ".").last ?? Substring(id)) }

    /// The picture with its tags, encoded again within the size limit.
    static func draw(_ tags: [Tag], on base64: String) throws -> ScreenPictureEncoder.Picture {
        guard let data = Data(base64Encoded: base64),
              let image = NSBitmapImageRep(data: data)?.cgImage,
              let context = CGContext(data: nil, width: image.width, height: image.height, bitsPerComponent: 8,
                  bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                  bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { throw ScreenPerceptionError.internalError }
        let height = CGFloat(image.height)
        context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
        let font = NSFont.monospacedDigitSystemFont(ofSize: 11, weight: .bold)
        for tag in tags {
            let box = CGRect(x: tag.frame.minX, y: height - tag.frame.maxY, width: tag.frame.width, height: tag.frame.height)
            context.setStrokeColor(NSColor.systemPink.cgColor)
            context.stroke(box, width: 1)
            let text = number(tag.node.id) as NSString
            let size = text.size(withAttributes: [.font: font])
            let badge = CGRect(x: box.minX, y: box.maxY - size.height, width: size.width + 4, height: size.height)
            context.setFillColor(NSColor.black.cgColor)
            context.fill(badge)
            text.draw(at: CGPoint(x: badge.minX + 2, y: badge.minY),
                      withAttributes: [.font: font, .foregroundColor: NSColor.white])
        }
        guard let drawn = context.makeImage(),
              let png = NSBitmapImageRep(cgImage: drawn).representation(using: .png, properties: [:]) else {
            throw ScreenPerceptionError.internalError
        }
        return try ScreenPictureEncoder.jpeg(from: png)
    }
}
