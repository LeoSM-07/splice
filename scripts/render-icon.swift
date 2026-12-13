// Rasterise macos/AppIcon.svg at the given pixel sizes with AppKit's built-in SVG support,
// adding the soft drop shadow from Apple's macOS icon template.
// Usage: swift scripts/render-icon.swift <in.svg> <out-dir> <name>=<px> ...
// Each size is drawn from the vector, not downsampled, so small sizes stay crisp and
// have premultiplied edges with no light halo on dark backgrounds.
import AppKit

let args = CommandLine.arguments
guard args.count >= 4, let svg = NSImage(contentsOf: URL(fileURLWithPath: args[1])) else {
    FileHandle.standardError.write("usage: render-icon.swift <in.svg> <out-dir> <name>=<px> ... (and the SVG must load)\n".data(using: .utf8)!)
    exit(1)
}
let outDir = URL(fileURLWithPath: args[2])

for spec in args[3...] {
    let parts = spec.split(separator: "=")
    guard parts.count == 2, let px = Int(parts[1]) else { fatalError("bad size spec \(spec)") }
    let s = CGFloat(px) / 1024
    guard let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px,
                                     bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                                     colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0) else { exit(1) }
    rep.size = NSSize(width: px, height: px)
    NSGraphicsContext.saveGraphicsState()
    let ctx = NSGraphicsContext(bitmapImageRep: rep)!
    ctx.imageInterpolation = .high
    NSGraphicsContext.current = ctx
    // Template shadow: black 30%, 10 pt down, 20 pt blur at 1024; skipped below 64 px where it only muddies the edge.
    if px >= 64 {
        let shadow = NSShadow()
        shadow.shadowColor = NSColor.black.withAlphaComponent(0.3)
        shadow.shadowOffset = NSSize(width: 0, height: -10 * s)
        shadow.shadowBlurRadius = 20 * s
        shadow.set()
    }
    svg.draw(in: NSRect(x: 0, y: 0, width: px, height: px), from: .zero, operation: .sourceOver, fraction: 1)
    NSGraphicsContext.restoreGraphicsState()
    let png = rep.representation(using: .png, properties: [:])!
    try! png.write(to: outDir.appendingPathComponent("\(parts[0]).png"))
}
