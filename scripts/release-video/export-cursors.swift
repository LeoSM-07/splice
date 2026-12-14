// Exports macOS's own pointer artwork for the release video's compositor.
//
//     swift scripts/release-video/export-cursors.swift OUT_DIR [SCALE]
//
// Writes OUT_DIR/cursor-{arrow,hand,ibeam}.png at SCALE px a point (default 8) and
// OUT_DIR/cursors.json with each one's size in points and hotspot (top-left origin, points,
// including the padding added for the shadow). Sources, sharpest first:
// - the pointing hand: HIServices' vector cursor.pdf for this macOS (`macos27/pointinghand`,
//   else `pointinghand`), with the hotspot from its info.plist;
// - the arrow and I-beam: AppKit's `NSCursor.arrow` / `.iBeam`, drawn from their largest bitmap
//   representation (10x on macOS 27).
// Each gets the drop shadow the window server adds to cursors (HIServices' info.plist: 2 pt
// blur, 1 pt down, black at 45%). The artwork is Apple's, so it is generated on the Mac that
// renders the video and kept out of the repository.
import AppKit

_ = NSApplication.shared
NSApp.setActivationPolicy(.prohibited)

let args = CommandLine.arguments
guard args.count >= 2 else {
    FileHandle.standardError.write("usage: export-cursors.swift OUT_DIR [SCALE]\n".data(using: .utf8)!)
    exit(2)
}
let out = URL(fileURLWithPath: args[1], isDirectory: true)
let scale = args.count > 2 ? CGFloat(Double(args[2]) ?? 8) : 8
try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)

let hiservices = "/System/Library/Frameworks/ApplicationServices.framework/Versions/A/Frameworks/HIServices.framework/Versions/A/Resources/cursors"

/// The vector hand and its hotspot, if this macOS ships them.
func vectorCursor(_ names: [String]) -> (NSImage, NSPoint)? {
    for name in names {
        let dir = "\(hiservices)/\(name)"
        guard let img = NSImage(contentsOfFile: "\(dir)/cursor.pdf"),
              let plist = NSDictionary(contentsOfFile: "\(dir)/info.plist"),
              let hx = plist["hotx"] as? Double, let hy = plist["hoty"] as? Double else { continue }
        return (img, NSPoint(x: hx, y: hy))
    }
    return nil
}

/// What to draw for an AppKit cursor: its largest representation, at the image's point size.
func bestRep(_ cursor: NSCursor) -> (NSImageRep, NSSize) {
    let image = cursor.image
    let rep = image.representations.max(by: { $0.pixelsWide < $1.pixelsWide })!
    return (rep, image.size)
}

let pad: CGFloat = 4
var meta: [String: Any] = [:]

func export(_ name: String, size: NSSize, hot: NSPoint, draw: (NSRect) -> Void) throws {
    let wpx = Int(((size.width + pad * 2) * scale).rounded())
    let hpx = Int(((size.height + pad * 2) * scale).rounded())
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: wpx, pixelsHigh: hpx,
                               bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                               colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    rep.size = NSSize(width: size.width + pad * 2, height: size.height + pad * 2)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    NSGraphicsContext.current?.imageInterpolation = .high
    let shadow = NSShadow()
    shadow.shadowBlurRadius = 2
    shadow.shadowOffset = NSSize(width: 0, height: -1)
    shadow.shadowColor = NSColor(calibratedWhite: 0, alpha: 0.45)
    shadow.set()
    draw(NSRect(x: pad, y: pad, width: size.width, height: size.height))
    NSGraphicsContext.restoreGraphicsState()
    try rep.representation(using: .png, properties: [:])!.write(to: out.appendingPathComponent("cursor-\(name).png"))
    meta[name] = ["width": size.width + pad * 2, "height": size.height + pad * 2,
                  "hotX": hot.x + pad, "hotY": hot.y + pad, "scale": scale]
    print("\(name): \(size.width)x\(size.height) pt, hotspot \(hot)")
}

for (name, cursor) in [("arrow", NSCursor.arrow), ("ibeam", NSCursor.iBeam)] {
    let (rep, size) = bestRep(cursor)
    try export(name, size: size, hot: cursor.hotSpot) { rect in rep.draw(in: rect) }
}
if let (img, hot) = vectorCursor(["macos27/pointinghand", "pointinghand"]) {
    try export("hand", size: img.size, hot: hot) { rect in
        img.draw(in: rect, from: .zero, operation: .sourceOver, fraction: 1)
    }
} else {
    let (rep, size) = bestRep(NSCursor.pointingHand)
    try export("hand", size: size, hot: NSCursor.pointingHand.hotSpot) { rect in rep.draw(in: rect) }
}
let json = try JSONSerialization.data(withJSONObject: meta, options: [.prettyPrinted, .sortedKeys])
try json.write(to: out.appendingPathComponent("cursors.json"))
