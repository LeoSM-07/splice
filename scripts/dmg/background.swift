// Render the Splice DMG background at 1x and @2x and combine the pair into a HiDPI TIFF.
// Everything is drawn with CoreGraphics/CoreText at 660x400 pt so the same code produces
// pixel-exact 1x (660x400) and 2x (1320x800) copies; the arrow and install line sit at the
// same coordinates as the Finder icons configured by scripts/make-dmg.sh.
//
// Usage: swift scripts/dmg/background.swift [out-dir]
//   out-dir defaults to the directory containing this script.
//
// Fonts: scripts/dmg/fonts/Inter-{Regular,SemiBold}.ttf (the same Inter Rune bundles), or
// the Rune checkout under ~/.cargo/git/checkouts, or a system font as a last resort.
import CoreGraphics
import CoreText
import Foundation
import ImageIO

// Design canvas, in points. Keep in sync with scripts/dmg/settings.py.
let W: CGFloat = 660
let H: CGFloat = 400
let leftIconX: CGFloat = 165
let rightIconX: CGFloat = 495
let iconY: CGFloat = 150
// Finder draws the icon labels itself, centred about 83.5 pt below the icon anchor at
// text_size 14. They are near-black even in dark mode, so each label sits on a light
// capsule from the palette (like the app's #f0f0f0 text colour) to stay readable.
let labelCenterY: CGFloat = 233.5
let labelPlateWidth: CGFloat = 132
let labelPlateHeight: CGFloat = 30
let pillCenterY: CGFloat = 281
let pillHeight: CGFloat = 34

// Palette from the app (src/tokens or macos/AppIcon.svg): deep background, panel, elevated
// surface, primary/secondary text and accent.
func hex(_ v: UInt32, _ alpha: CGFloat = 1) -> CGColor {
    let r = CGFloat((v >> 16) & 0xff) / 255
    let g = CGFloat((v >> 8) & 0xff) / 255
    let b = CGFloat(v & 0xff) / 255
    return CGColor(colorSpace: CGColorSpace(name: CGColorSpace.sRGB)!, components: [r, g, b, alpha])!
}

let bgDeep = hex(0x080808)
let bgLift = hex(0x111111)
let panel = hex(0x161616)
let elevated = hex(0x242424)
let textPrimary = hex(0xF0F0F0)
let textSecondary = hex(0xA4A4A4)
let accent = hex(0x4392F7)

// Find Inter next to the script, then in the Rune cargo checkout.
let cwd = URL(fileURLWithPath: FileManager.default.currentDirectoryPath)
let sourceDir = URL(fileURLWithPath: (CommandLine.arguments[0] as NSString).deletingLastPathComponent,
                    relativeTo: cwd).standardizedFileURL
let outDir = CommandLine.arguments.count > 1
    ? URL(fileURLWithPath: CommandLine.arguments[1], relativeTo: cwd).standardizedFileURL
    : sourceDir

func findFontDir() -> URL? {
    let fm = FileManager.default
    var candidates: [URL] = []
    if let env = ProcessInfo.processInfo.environment["SPLICE_DMG_FONT_DIR"] {
        candidates.append(URL(fileURLWithPath: env))
    }
    candidates.append(sourceDir.appendingPathComponent("fonts"))
    candidates.append(URL(fileURLWithPath: fm.currentDirectoryPath).appendingPathComponent("scripts/dmg/fonts"))
    let home = fm.homeDirectoryForCurrentUser
    let checkouts = home.appendingPathComponent(".cargo/git/checkouts")
    if let dirs = try? fm.contentsOfDirectory(at: checkouts, includingPropertiesForKeys: nil) {
        for dir in dirs where dir.lastPathComponent.hasPrefix("rune-") {
            candidates.append(dir.appendingPathComponent("d81a070/crates/rune/assets"))
        }
    }
    for dir in candidates {
        if fm.fileExists(atPath: dir.appendingPathComponent("Inter-Regular.ttf").path),
           fm.fileExists(atPath: dir.appendingPathComponent("Inter-SemiBold.ttf").path) {
            return dir
        }
    }
    return nil
}

func loadFont(_ name: String, size: CGFloat, dir: URL?) -> CTFont {
    if let dir = dir {
        let url = dir.appendingPathComponent(name)
        if let provider = CGDataProvider(url: url as CFURL),
           let cgFont = CGFont(provider) {
            return CTFontCreateWithGraphicsFont(cgFont, size, nil, nil)
        }
    }
    // System fallback: keep the same visual weight so the layout still lines up.
    let fallback = name.contains("SemiBold") ? "HelveticaNeue-Medium" : "HelveticaNeue"
    return CTFontCreateWithName(fallback as CFString, size, nil)
}

let fontDir = findFontDir()
if fontDir == nil {
    FileHandle.standardError.write("warning: Inter not found; using the system font\n".data(using: .utf8)!)
}
let regular = loadFont("Inter-Regular.ttf", size: 15, dir: fontDir)
let semibold = loadFont("Inter-SemiBold.ttf", size: 15, dir: fontDir)

// Coordinates above are top-left design points; CoreGraphics is bottom-left, so convert.
func P(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: x, y: H - y) }

func render(scale: CGFloat) -> CGImage {
    let pw = Int(W * scale)
    let ph = Int(H * scale)
    let cs = CGColorSpace(name: CGColorSpace.sRGB)!
    let ctx = CGContext(data: nil, width: pw, height: ph, bitsPerComponent: 8, bytesPerRow: 0,
                        space: cs, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    ctx.interpolationQuality = .high
    ctx.setShouldAntialias(true)
    ctx.setAllowsAntialiasing(true)
    ctx.scaleBy(x: scale, y: scale)

    // 1. Deep background with a very soft radial lift behind the icons.
    ctx.setFillColor(bgDeep)
    ctx.fill(CGRect(x: 0, y: 0, width: W, height: H))
    let lift = CGGradient(colorsSpace: cs, colors: [bgLift, hex(0x0C0C0C), bgDeep] as CFArray,
                          locations: [0, 0.55, 1])!
    let center = P(W / 2, iconY - 6)
    ctx.drawRadialGradient(lift, startCenter: center, startRadius: 0,
                           endCenter: center, endRadius: 330,
                           options: [.drawsBeforeStartLocation])

    // 2. Light capsules behind Finder's icon labels (Splice.app on the left, Applications on
    //    the right). Finder's label text is dark regardless of appearance, so these keep it
    //    legible on the deep background.
    for centerX in [leftIconX, rightIconX] {
        let rect = CGRect(x: centerX - labelPlateWidth / 2,
                          y: H - (labelCenterY + labelPlateHeight / 2),
                          width: labelPlateWidth, height: labelPlateHeight)
        ctx.addPath(CGPath(roundedRect: rect, cornerWidth: labelPlateHeight / 2,
                           cornerHeight: labelPlateHeight / 2, transform: nil))
        ctx.setFillColor(textPrimary)
        ctx.fillPath()
    }

    // 3. Arrow between the two icon slots, in the app accent, with a faint lift underneath so
    //    it reads clearly on the dark background.
    let arrowY = iconY
    let arrowStart = P(286, arrowY)
    let arrowEnd = P(374, arrowY)
    let arrow = CGMutablePath()
    arrow.move(to: arrowStart)
    arrow.addLine(to: arrowEnd)
    arrow.move(to: P(374 - 14, arrowY - 13))
    arrow.addLine(to: arrowEnd)
    arrow.addLine(to: P(374 - 14, arrowY + 13))
    ctx.saveGState()
    ctx.setShadow(offset: .zero, blur: 14, color: hex(0x4392F7, 0.35))
    ctx.addPath(arrow)
    ctx.setStrokeColor(accent)
    ctx.setLineWidth(3.2)
    ctx.setLineCap(.round)
    ctx.setLineJoin(.round)
    ctx.strokePath()
    ctx.restoreGState()
    // A crisp second pass keeps the line sharp on top of its own glow.
    ctx.addPath(arrow)
    ctx.setStrokeColor(accent)
    ctx.setLineWidth(3.2)
    ctx.setLineCap(.round)
    ctx.setLineJoin(.round)
    ctx.strokePath()

    // 4. Install hint in an elevated pill: panel fill with a hairline ring.
    let parts: [(String, CTFont, CGColor)] = [
        ("Drag ", regular, textSecondary),
        ("Splice", semibold, textPrimary),
        (" to ", regular, textSecondary),
        ("Applications", semibold, textPrimary),
        (" to install", regular, textSecondary),
    ]
    var lines: [(CTLine, CGColor)] = []
    var textWidth: CGFloat = 0
    for (text, font, color) in parts {
        let attrs: [NSAttributedString.Key: Any] = [
            NSAttributedString.Key(kCTFontAttributeName as String): font,
            NSAttributedString.Key(kCTForegroundColorAttributeName as String): color
        ]
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attrs))
        textWidth += CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil))
        lines.append((line, color))
    }
    let pillWidth = ceil(textWidth) + 56
    let pillRect = CGRect(x: (W - pillWidth) / 2, y: H - (pillCenterY + pillHeight / 2),
                          width: pillWidth, height: pillHeight)
    let pillPath = CGPath(roundedRect: pillRect, cornerWidth: 11, cornerHeight: 11, transform: nil)
    ctx.addPath(pillPath)
    ctx.setFillColor(panel)
    ctx.fillPath()
    ctx.addPath(pillPath)
    ctx.setStrokeColor(elevated)
    ctx.setLineWidth(1)
    ctx.strokePath()

    let capHeight = CTFontGetCapHeight(semibold)
    let baseline = pillCenterY + capHeight / 2
    var penX = (W - textWidth) / 2
    ctx.textMatrix = .identity
    for (line, color) in lines {
        let width = CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil))
        ctx.textPosition = CGPoint(x: penX, y: H - baseline)
        ctx.setFillColor(color)
        CTLineDraw(line, ctx)
        penX += width
    }

    return ctx.makeImage()!
}

func writePNG(_ image: CGImage, to url: URL) {
    guard let dest = CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil) else {
        fatalError("cannot create \(url.path)")
    }
    CGImageDestinationAddImage(dest, image, nil)
    guard CGImageDestinationFinalize(dest) else { fatalError("cannot write \(url.path)") }
}

try FileManager.default.createDirectory(at: outDir, withIntermediateDirectories: true)
let oneX = outDir.appendingPathComponent("background.png")
let twoX = outDir.appendingPathComponent("background@2x.png")
let tiff = outDir.appendingPathComponent("background.tiff")
writePNG(render(scale: 1), to: oneX)
writePNG(render(scale: 2), to: twoX)

let tiffutil = Process()
tiffutil.executableURL = URL(fileURLWithPath: "/usr/bin/tiffutil")
tiffutil.arguments = ["-cathidpicheck", oneX.path, twoX.path, "-out", tiff.path]
try tiffutil.run()
tiffutil.waitUntilExit()
guard tiffutil.terminationStatus == 0 else {
    FileHandle.standardError.write("error: tiffutil failed\n".data(using: .utf8)!)
    exit(1)
}
print("wrote \(oneX.path), \(twoX.path), \(tiff.path)")
