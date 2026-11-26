// ABOUTME: Clicks controls in a test-owned window using local AppKit events.
// ABOUTME: Delivers the release to the same window without posting system-wide input.
import AppKit
import Vision

private enum OwnedWindowError: Error { case missingMouseEvents, missingPixels }

@MainActor
func recognizedText(in view: NSView) throws -> [VNRecognizedText] {
    view.layoutSubtreeIfNeeded()
    guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { throw OwnedWindowError.missingPixels }
    view.cacheDisplay(in: view.bounds, to: bitmap)
    guard let content = bitmap.cgImage,
          let context = CGContext(data: nil, width: content.width, height: content.height,
                                  bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { throw OwnedWindowError.missingPixels }
    // AppKit caches the view without its window background. Vision needs the visible contrast.
    let bounds = CGRect(x: 0, y: 0, width: content.width, height: content.height)
    view.effectiveAppearance.performAsCurrentDrawingAppearance {
        context.setFillColor((view.window?.backgroundColor ?? .windowBackgroundColor).cgColor)
        context.fill(bounds)
    }
    context.draw(content, in: bounds)
    guard let image = context.makeImage() else { throw OwnedWindowError.missingPixels }
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = .accurate
    request.usesLanguageCorrection = false
    try VNImageRequestHandler(cgImage: image).perform([request])
    return (request.results ?? []).compactMap { $0.topCandidates(1).first }
}

@MainActor
func clickOwnedWindow(_ window: NSWindow, at point: NSPoint) throws {
    let events = [NSEvent.EventType.leftMouseDown, .leftMouseUp].compactMap { type in
        NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                           windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1)
    }
    guard events.count == 2 else { throw OwnedWindowError.missingMouseEvents }
    NSApplication.shared.postEvent(events[1], atStart: true)
    window.sendEvent(events[0])
    if let release = NSApplication.shared.nextEvent(matching: .leftMouseUp, until: .distantPast, inMode: .default, dequeue: true),
       release.windowNumber == window.windowNumber { window.sendEvent(release) }
    RunLoop.current.run(until: Date().addingTimeInterval(0.1))
}
