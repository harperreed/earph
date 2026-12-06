// ABOUTME: Decodes bounded album artwork from an engine snapshot.
// ABOUTME: Uses the supplied thumbnail when a detailed image is unavailable.
import CoreGraphics
import Foundation
import ImageIO
import UniformTypeIdentifiers

func albumCoverImage(_ cover: JSONValue) -> CGImage? {
    let maxBytes = 256 * 1024
    if let encoded = cover["detail_png"].string, encoded.utf8.count <= 4 * ((maxBytes + 2) / 3),
       let data = Data(base64Encoded: encoded), data.count <= maxBytes,
       let source = CGImageSourceCreateWithData(data as CFData, nil),
       CGImageSourceGetType(source) as String? == UTType.png.identifier,
       CGImageSourceGetCount(source) == 1, CGImageSourceGetStatus(source) == .statusComplete,
       let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
       let width = properties[kCGImagePropertyPixelWidth] as? Int, (1...680).contains(width),
       let height = properties[kCGImagePropertyPixelHeight] as? Int, (1...680).contains(height),
       let image = CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary),
       CGImageSourceGetStatusAtIndex(source, 0) == .statusComplete {
        return image
    }
    return coverThumbnailImage(cover)
}

func coverThumbnailImage(_ thumbnail: JSONValue) -> CGImage? {
    guard let w = thumbnail["width"].uint, (1...96).contains(w),
          let h = thumbnail["height"].uint, (1...96).contains(h),
          let rgba = thumbnail["rgba"].string else { return nil }
    let width = Int(w), height = Int(h)
    let byteCount = width * height * 4
    guard rgba.utf8.count == 4 * ((byteCount + 2) / 3),
          let bytes = Data(base64Encoded: rgba), bytes.count == byteCount,
          let provider = CGDataProvider(data: bytes as CFData),
          let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
    return CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
                   bytesPerRow: width * 4, space: space,
                   bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                   provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
}
