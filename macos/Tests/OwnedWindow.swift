// ABOUTME: Clicks controls in a test-owned window using local AppKit events.
// ABOUTME: Delivers the release to the same window without posting system-wide input.
import AppKit
import Vision

private enum OwnedWindowError: Error { case missingMouseEvents, missingPixels, missingControl(String, [String]) }

@MainActor private var textRecognitionRevision = VNRecognizeTextRequest.defaultRevision

@MainActor
func ownedWindowPixels(in view: NSView) throws -> CGImage {
    view.layoutSubtreeIfNeeded()
    guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { throw OwnedWindowError.missingPixels }
    return try ownedWindowPixels(in: view, bitmap: bitmap)
}

// Redraw text at 2x because recognition can drop letters from a display without Retina scaling.
@MainActor
func ownedTextPixels(in view: NSView) throws -> CGImage {
    view.layoutSubtreeIfNeeded()
    let scale: CGFloat = 2
    guard let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int((view.bounds.width * scale).rounded(.up)),
                                        pixelsHigh: Int((view.bounds.height * scale).rounded(.up)), bitsPerSample: 8,
                                        samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                                        bytesPerRow: 0, bitsPerPixel: 0) else { throw OwnedWindowError.missingPixels }
    bitmap.size = view.bounds.size
    var redrawn: [(CALayer, CGFloat)] = []
    func redraw(_ layer: CALayer, at scale: CGFloat) {
        layer.contentsScale = scale
        layer.setNeedsDisplay()
        layer.displayIfNeeded()
    }
    func drawsItself(_ layer: CALayer) -> Bool {
        if layer.delegate is NSView { return true }
        return [#selector(CALayer.draw(in:)), #selector(CALayer.display)].contains {
            class_getMethodImplementation(type(of: layer), $0) != class_getMethodImplementation(CALayer.self, $0)
        }
    }
    func sharpen(_ layer: CALayer) {
        // Album art is assigned to its layer without drawing code, so a redraw would erase it.
        if layer.contents != nil, layer.contentsScale < scale, drawsItself(layer) {
            redrawn.append((layer, layer.contentsScale))
            redraw(layer, at: scale)
        }
        layer.sublayers?.forEach(sharpen)
    }
    if let layer = view.layer { sharpen(layer) }
    defer { for (layer, original) in redrawn { redraw(layer, at: original) } }
    return try ownedWindowPixels(in: view, bitmap: bitmap)
}

@MainActor
private func ownedWindowPixels(in view: NSView, bitmap: NSBitmapImageRep) throws -> CGImage {
    view.cacheDisplay(in: view.bounds, to: bitmap)
    guard let content = bitmap.cgImage,
          let context = CGContext(data: nil, width: content.width, height: content.height,
                                  bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                                  bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue) else { throw OwnedWindowError.missingPixels }
    // A popover's clear window relies on the system backdrop beneath its cached view.
    let bounds = CGRect(x: 0, y: 0, width: content.width, height: content.height)
    view.effectiveAppearance.performAsCurrentDrawingAppearance {
        context.setFillColor(NSColor.windowBackgroundColor.cgColor)
        context.fill(bounds)
        if let background = view.window?.backgroundColor {
            context.setFillColor(background.cgColor)
            context.fill(bounds)
        }
    }
    context.draw(content, in: bounds)
    guard let image = context.makeImage() else { throw OwnedWindowError.missingPixels }
    return image
}

@MainActor
func recognizedText(in view: NSView) throws -> [VNRecognizedText] {
    let image = try ownedTextPixels(in: view)
    func recognize(revision: Int) throws -> [VNRecognizedText] {
        let request = VNRecognizeTextRequest()
        request.revision = revision
        request.recognitionLevel = .accurate
        request.usesLanguageCorrection = false
        try VNImageRequestHandler(cgImage: image).perform([request])
        return (request.results ?? []).compactMap { $0.topCandidates(1).first }
    }
    do {
        return try recognize(revision: textRecognitionRevision)
    } catch {
        // Some Mac runners cannot start the default Vision model. Keep the accurate recognizer and the same pixels.
        guard let previous = VNRecognizeTextRequest.supportedRevisions.integerLessThan(textRecognitionRevision) else { throw error }
        FileHandle.standardError.write(Data("Vision revision \(textRecognitionRevision) failed: \(error). Trying supported revision \(previous).\n".utf8))
        let result = try recognize(revision: previous)
        textRecognitionRevision = previous
        return result
    }
}

@MainActor
func clickOwnedWindow(_ window: NSWindow, at point: NSPoint) throws {
    let events = [NSEvent.EventType.leftMouseDown, .leftMouseUp].compactMap { type in
        NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                           windowNumber: window.windowNumber, context: nil, eventNumber: type == .leftMouseDown ? 1 : 2,
                           clickCount: 1, pressure: type == .leftMouseDown ? 1 : 0)
    }
    guard events.count == 2 else { throw OwnedWindowError.missingMouseEvents }
    // AppKit uses currentEvent to deliver clicks to sheets even when the test app is inactive.
    NSApp.postEvent(events[1], atStart: true)
    NSApp.postEvent(events[0], atStart: true)
    guard let down = NSApp.nextEvent(matching: .leftMouseDown, until: .distantPast, inMode: .default, dequeue: true),
          down.windowNumber == window.windowNumber else { throw OwnedWindowError.missingMouseEvents }
    NSApp.sendEvent(down)
    if NSApp.nextEvent(matching: .leftMouseUp, until: .distantPast, inMode: .default, dequeue: false)?.windowNumber == window.windowNumber,
       let release = NSApp.nextEvent(matching: .leftMouseUp, until: .distantPast, inMode: .default, dequeue: true) {
        NSApp.sendEvent(release)
    }
    RunLoop.current.run(until: Date().addingTimeInterval(0.1))
}

// Resolve the visible SwiftUI control inside this window so an icon-only label can drive an actual click.
@MainActor
func ownedControlRect(_ identifier: String, in window: NSWindow, label: String? = nil) throws -> CGRect {
    var visited = Set<ObjectIdentifier>()
    var identifiers: [String] = []
    func lookup(_ item: Any) -> CGRect? {
        guard let element = item as? NSObject, visited.insert(ObjectIdentifier(element)).inserted else { return nil }
        // SwiftUI exposes these AppKit accessibility accessors without declaring NSAccessibilityProtocol.
        func attribute(_ key: String) -> Any? {
            element.responds(to: NSSelectorFromString(key)) ? element.value(forKey: key) : nil
        }
        let candidate = attribute("accessibilityIdentifier") as? String
        if let candidate, candidate.hasPrefix("listener-"), !candidate.hasPrefix("listener-device-") {
            identifiers.append(candidate)
        }
        if candidate == identifier, label == nil || attribute("accessibilityLabel") as? String == label
            || attribute("accessibilityTitle") as? String == label, let frame = attribute("accessibilityFrame") as? NSValue {
            let rect = window.convertFromScreen(frame.rectValue)
            if let content = window.contentView, content.convert(content.visibleRect, to: nil).contains(NSPoint(x: rect.midX, y: rect.midY)),
               rect.width > 0 && rect.height > 0 { return rect }
        }
        for child in attribute("accessibilityChildren") as? [Any] ?? [] {
            if let rect = lookup(child) { return rect }
        }
        if let view = item as? NSView {
            for subview in view.subviews where !subview.isHiddenOrHasHiddenAncestor {
                if let rect = lookup(subview) { return rect }
            }
        }
        return nil
    }
    guard let view = window.contentView, let rect = lookup(view) else {
        throw OwnedWindowError.missingControl(identifier, identifiers)
    }
    return rect
}

@MainActor
func clickOwnedControl(_ identifier: String, in window: NSWindow) throws {
    let rect = try ownedControlRect(identifier, in: window)
    try clickOwnedWindow(window, at: NSPoint(x: rect.midX, y: rect.midY))
}

@MainActor
func pressVisibleControl(_ label: String, in hosting: NSView, window: NSWindow) throws {
    let lines = try recognizedText(in: hosting)
    for line in lines {
        guard let range = line.string.range(of: label, options: .caseInsensitive),
              let bounds = try line.boundingBox(for: range)?.boundingBox else { continue }
        let point = NSPoint(x: bounds.midX * hosting.bounds.width,
                            y: (hosting.isFlipped ? 1 - bounds.midY : bounds.midY) * hosting.bounds.height)
        try clickOwnedWindow(window, at: hosting.convert(point, to: nil))
        return
    }
    throw OwnedWindowError.missingControl(label, lines.map(\.string))
}
