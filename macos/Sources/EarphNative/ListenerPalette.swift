// ABOUTME: Extracts the receiver's dark palette from a small sRGB cover sample.
// ABOUTME: Clusters colors in OKLab and checks contrast after clipping to displayable RGB.
import Foundation

struct AlbumColor: Equatable, Sendable {
    let rgb: SIMD3<Double>

    init(_ hex: Int) {
        rgb = SIMD3(Double(hex >> 16), Double((hex >> 8) & 255), Double(hex & 255)) / 255
    }

    private var linear: SIMD3<Double> {
        func decode(_ x: Double) -> Double { x <= 0.04045 ? x / 12.92 : pow((x + 0.055) / 1.055, 2.4) }
        return SIMD3(decode(rgb.x), decode(rgb.y), decode(rgb.z))
    }

    private var luminance: Double { (linear * SIMD3(0.2126, 0.7152, 0.0722)).sum() }
    func contrast(with other: AlbumColor) -> Double {
        let a = luminance + 0.05
        let b = other.luminance + 0.05
        return max(a, b) / min(a, b)
    }

    fileprivate var lab: Lab {
        let c = linear
        let l = cbrt((c * SIMD3(0.41222147, 0.53633254, 0.05144599)).sum())
        let m = cbrt((c * SIMD3(0.21190350, 0.68069955, 0.10739696)).sum())
        let s = cbrt((c * SIMD3(0.08830246, 0.28171884, 0.62997870)).sum())
        return Lab(
            0.21045426 * l + 0.79361779 * m - 0.00407205 * s,
            1.97799850 * l - 2.42859221 * m + 0.45059371 * s,
            0.02590404 * l + 0.78277177 * m - 0.80867577 * s)
    }

    fileprivate init(lab: Lab) {
        func cube(_ x: Double) -> Double { x * x * x }
        func encode(_ x: Double) -> Double {
            x <= 0.0031308 ? max(0, 12.92 * x) : min(1, 1.055 * pow(x, 1 / 2.4) - 0.055)
        }
        let l = cube(lab.x + 0.39633778 * lab.y + 0.21580376 * lab.z)
        let m = cube(lab.x - 0.10556135 * lab.y - 0.06385417 * lab.z)
        let s = cube(lab.x - 0.08948418 * lab.y - 1.29148555 * lab.z)
        rgb = SIMD3(
            encode(4.07674166 * l - 3.30771159 * m + 0.23096993 * s),
            encode(-1.26843800 * l + 2.60975740 * m - 0.34131940 * s),
            encode(-0.00419609 * l - 0.70341861 * m + 1.70761470 * s))
    }
}

private typealias Lab = SIMD3<Double>

extension Lab {
    fileprivate var chroma: Double { hypot(y, z) }
    fileprivate var hue: Double { atan2(z, y) }
    fileprivate func shade(_ lightness: Double, _ saturation: Double) -> AlbumColor {
        AlbumColor(lab: Lab(lightness, saturation * cos(hue), saturation * sin(hue)))
    }
    fileprivate func ink(_ lightness: Double, _ saturation: Double, on background: AlbumColor) -> AlbumColor {
        for l in stride(from: lightness, through: 1, by: 0.01) {
            let candidate = shade(l, saturation)
            if candidate.contrast(with: background) >= 4.5 { return candidate }
        }
        return AlbumColor(0xffffff)
    }
}

struct ListenerPalette: Equatable, Sendable {
    let ground, surface, surface2, pop, border, track: AlbumColor
    let text, secondary, tertiary, accent, onAccent: AlbumColor

    static let neutral = ListenerPalette(
        ground: AlbumColor(0x121214), light: AlbumColor(0xf5f5f7).lab,
        highlight: AlbumColor(0xe8a23a).lab, fallback: true)

    private init(ground: AlbumColor, light: Lab, highlight: Lab, fallback: Bool = false) {
        let base = ground.lab
        self.ground = ground
        surface = base.shade(base.x + 0.04, base.chroma)
        surface2 = base.shade(base.x + 0.07, base.chroma)
        pop = base.shade(base.x + 0.03, base.chroma)
        border = base.shade(base.x + 0.12, base.chroma)
        track = base.shade(base.x + 0.09, base.chroma)
        text = light.ink(max(light.x, 0.94), min(light.chroma, 0.02), on: ground)
        secondary = light.ink(0.82, min(light.chroma, 0.035), on: surface2)
        tertiary = base.ink(0.66, min(base.chroma, 0.035), on: surface2)
        let dark = base.shade(0.18, base.chroma)
        onAccent = dark
        let background = dark.contrast(with: AlbumColor(0)) > ground.contrast(with: AlbumColor(0)) ? dark : ground
        accent = fallback ? AlbumColor(0xe8a23a) : highlight.ink(highlight.x, highlight.chroma, on: background)
    }

    static func extract(_ samples: [AlbumColor]) -> ListenerPalette {
        let colors = clusters(samples.map(\.lab))
        guard let base = colors.first, let light = colors.max(by: { $0.x < $1.x }) else { return .neutral }
        let vivid = colors.filter { $0.chroma > 0.06 }.sorted { $0.chroma > $1.chroma }
        let different = vivid.first { cos($0.hue - base.hue) <= cos(25 * .pi / 180) }
        let mono = light.chroma < 0.001 ? neutral.accent.lab : light.shade(0.78, 0.12).lab
        return ListenerPalette(
            ground: base.shade(0.19, min(0.065, base.chroma * 0.6)),
            light: light, highlight: different ?? vivid.first ?? mono)
    }

    // Farthest-first seeds avoid random shifts when the same album returns.
    private static func clusters(_ pixels: [Lab]) -> [Lab] {
        guard let darkest = pixels.min(by: { $0.x < $1.x }) else { return [] }
        var centers = [darkest]
        var nearest = Array(repeating: Double.infinity, count: pixels.count)
        while centers.count < 5, let seed = centers.last {
            for i in pixels.indices {
                let d = pixels[i] - seed
                nearest[i] = min(nearest[i], (d * d).sum())
            }
            guard let index = nearest.indices.max(by: { nearest[$0] < nearest[$1] }), nearest[index] > 1e-6 else {
                break
            }
            centers.append(pixels[index])
        }
        var counts = [Int]()
        for _ in 0..<10 {
            var sums = Array(repeating: Lab.zero, count: centers.count)
            counts = Array(repeating: 0, count: centers.count)
            for pixel in pixels {
                var best = 0
                var distance = Double.infinity
                for i in centers.indices {
                    let delta = pixel - centers[i]
                    let squared = (delta * delta).sum()
                    if squared < distance {
                        best = i
                        distance = squared
                    }
                }
                sums[best] += pixel
                counts[best] += 1
            }
            let previous = centers
            for i in centers.indices where counts[i] > 0 { centers[i] = sums[i] / Double(counts[i]) }
            if centers == previous { break }
        }
        return centers.indices.filter { counts[$0] > 0 }.sorted { counts[$0] > counts[$1] }.map { centers[$0] }
    }
}
