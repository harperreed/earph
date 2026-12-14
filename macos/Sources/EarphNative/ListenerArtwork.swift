// ABOUTME: Decodes server artwork and extracts its palette away from the main actor.
// ABOUTME: Keeps a bounded cache keyed by the session and the owner's artwork identity.
import SwiftUI

extension AlbumColor {
    var color: Color { Color(.sRGB, red: rgb.x, green: rgb.y, blue: rgb.z) }
}

struct ListenerCoverKey: Equatable, Sendable {
    let owner, session, cover, detail: JSONValue
    let detailed: Bool

    init?(_ snapshot: NativeSnapshot?) {
        guard let snapshot, snapshot.listenerServerStreaming, snapshot.state["sendspin_cover_id"] != .null,
            snapshot.root["sendspin_cover"] != .null
        else { return nil }
        owner = snapshot.state["owner_id"]
        session = snapshot.state["session_id"]
        cover = snapshot.state["sendspin_cover_id"]
        let thumbnail = snapshot.root["sendspin_cover"]
        detail = thumbnail["detail_id"]
        detailed = thumbnail["detail_png"].string != nil
    }
}

struct ListenerArtwork: Sendable {
    let key: ListenerCoverKey
    let image: CGImage
    let palette: ListenerPalette
}

actor ListenerArtworkCache {
    static let shared = ListenerArtworkCache()
    private var entries: [ListenerArtwork] = []

    func load(_ key: ListenerCoverKey, cover: JSONValue) -> ListenerArtwork? {
        if let index = entries.firstIndex(where: { $0.key == key }) {
            let hit = entries.remove(at: index)
            entries.append(hit)
            return hit
        }
        guard !Task.isCancelled, let image = albumCoverImage(cover) else { return nil }
        let palette = ListenerPalette.extract(Self.samples(image))
        let entry = ListenerArtwork(key: key, image: image, palette: palette)
        if entries.count == 4 { entries.removeFirst() }
        entries.append(entry)
        return entry
    }

    private static func samples(_ image: CGImage) -> [AlbumColor] {
        let side = 64
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
            let context = CGContext(
                data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: side * 4,
                space: space,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
                    | CGBitmapInfo.byteOrder32Big.rawValue),
            let bytes = context.data?.assumingMemoryBound(to: UInt8.self)
        else { return [] }
        context.interpolationQuality = .high
        defer { withExtendedLifetime(context) {} }
        context.draw(image, in: CGRect(x: 0, y: 0, width: side, height: side))
        var colors: [AlbumColor] = []
        colors.reserveCapacity(side * side)
        for offset in stride(from: 0, to: side * side * 4, by: 4) {
            let alpha = Int(bytes[offset + 3])
            guard alpha >= 32 else { continue }
            func channel(_ i: Int) -> Int { min(255, Int(bytes[offset + i]) * 255 / alpha) }
            colors.append(AlbumColor(channel(0) << 16 | channel(1) << 8 | channel(2)))
        }
        return colors
    }
}

struct ListenerTitleMaterial: NSViewRepresentable {
    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.material = .titlebar
        view.blendingMode = .withinWindow
        view.state = .active
        return view
    }
    func updateNSView(_ view: NSVisualEffectView, context: Context) {}
}
