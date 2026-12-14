// Render the Splice DMG background at 1x and @2x and combine the pair into a HiDPI TIFF.
// Everything is drawn with CoreGraphics/CoreText at 660x400 pt so the same code produces
// pixel-exact 1x (660x400) and 2x (1320x800) copies. The artwork mirrors the app window:
// a #080808 titlebar band with the "Splice" wordmark at the top left, and the app's inset
// #161616 panel (inset 8, radius 12, 1 pt hairline border) below it.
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
// Finder's titlebar takes the top 32 pt of the window on macOS 26/27, leaving 368 pt of
// content. All artwork lives in that area; the bottom 32 pt of the image is bleed.
let visibleH: CGFloat = 368
// The app's main panel geometry from src/view.rs: titlebar BAR_H 52, INSET 8, PANEL_R 12.
let barH: CGFloat = 52
let inset: CGFloat = 8
let panelR: CGFloat = 12
let panelRect = CGRect(x: inset, y: barH, width: W - 2 * inset, height: visibleH - barH - inset)
// Icon slots and copy, in top-left design coordinates. The arrow sits on the icon centre line
// and the hint is centred at the bottom of the panel.
let leftIconX: CGFloat = 165
let rightIconX: CGFloat = 495
let iconY: CGFloat = 170
let labelCenterY: CGFloat = iconY + 84.5
let hintCenterY: CGFloat = 326

// Palette from the app (src/view.rs theme): #080808 window/titlebar, #161616 inset panel,
// #242424 hairline, #f0f0f0 primary and #a4a4a4 secondary text, #4392f7 accent.
func hex(_ v: UInt32, _ alpha: CGFloat = 1) -> CGColor {
    let r = CGFloat((v >> 16) & 0xff) / 255
    let g = CGFloat((v >> 8) & 0xff) / 255
    let b = CGFloat(v & 0xff) / 255
    return CGColor(colorSpace: CGColorSpace(name: CGColorSpace.sRGB)!, components: [r, g, b, alpha])!
}

let bg = hex(0x080808)
let panelFill = hex(0x161616)
let panelBorder = hex(0x242424)
let textPrimary = hex(0xF0F0F0)
let textSecondary = hex(0xA4A4A4)
let accent = hex(0x4392F7)
let labelStrip = hex(0xA4A4A4)
let labelStripHeight: CGFloat = 21
let labelStripRadius: CGFloat = 5
let labelStrips: [(CGFloat, CGFloat)] = [(leftIconX, 80), (rightIconX, 104)]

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
let regular = loadFont("Inter-Regular.ttf", size: 13, dir: fontDir)
let semibold = loadFont("Inter-SemiBold.ttf", size: 14, dir: fontDir)

// Coordinates above are top-left design points; CoreGraphics is bottom-left, so convert.
func P(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: x, y: H - y) }
func R(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat) -> CGRect {
    CGRect(x: x, y: H - y - h, width: w, height: h)
}

func makeLine(_ text: String, font: CTFont, color: CGColor) -> CTLine {
    let attrs: [NSAttributedString.Key: Any] = [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): color
    ]
    return CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attrs))
}

func lineWidth(_ line: CTLine) -> CGFloat {
    CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil))
}

func draw(_ line: CTLine, x: CGFloat, baselineTop: CGFloat, in ctx: CGContext) {
    ctx.textMatrix = .identity
    ctx.textPosition = CGPoint(x: x, y: H - baselineTop)
    CTLineDraw(line, ctx)
}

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

    // 1. Window background and titlebar band (#080808), same as the app's root.
    ctx.setFillColor(bg)
    ctx.fill(CGRect(x: 0, y: 0, width: W, height: H))

    // 2. The app's inset panel: #161616, radius 12, same 8 pt side/bottom margins as src/view.rs.
    let panel = CGPath(roundedRect: R(panelRect.minX, panelRect.minY, panelRect.width, panelRect.height),
                       cornerWidth: panelR, cornerHeight: panelR, transform: nil)
    ctx.addPath(panel)
    ctx.setFillColor(panelFill)
    ctx.fillPath()
    // 1 pt hairline just inside the panel edge (t.card_border / #242424).
    let borderRect = R(panelRect.minX + 0.5, panelRect.minY + 0.5,
                       panelRect.width - 1, panelRect.height - 1)
    ctx.addPath(CGPath(roundedRect: borderRect, cornerWidth: panelR - 0.5, cornerHeight: panelR - 0.5, transform: nil))
    ctx.setStrokeColor(panelBorder)
    ctx.setLineWidth(1)
    ctx.strokePath()

    // 2b. Finder always draws icon labels near-black when the window has a background image
    //     (checked on macOS 27: light mode; dark mode behaves the same). Keep the area just
    //     behind each label a quiet mid-grey so the dark Finder text stays readable.
    for (centerX, stripWidth) in labelStrips {
        let strip = R(centerX - stripWidth / 2, labelCenterY - labelStripHeight / 2,
                      stripWidth, labelStripHeight)
        ctx.addPath(CGPath(roundedRect: strip, cornerWidth: labelStripRadius, cornerHeight: labelStripRadius, transform: nil))
        ctx.setFillColor(labelStrip)
        ctx.fillPath()
    }

    // 3. "Splice" wordmark in the titlebar band, top left, in the app's titlebar type
    //    (Inter semibold 14, #f0f0f0), inset 16 pt from the panel's left edge like the app's
    //    titlebar title padding and centred vertically in the band.
    let wordmark = makeLine("Splice", font: semibold, color: textPrimary)
    let wordmarkBaseline = barH / 2 + CTFontGetCapHeight(semibold) / 2
    draw(wordmark, x: panelRect.minX + 16, baselineTop: wordmarkBaseline, in: ctx)

    // 4. Clean accent arrow between the two icon slots, solid shaft and head like the app's
    //    play glyph, centred on the icon line.
    ctx.setFillColor(accent)
    ctx.setStrokeColor(accent)
    ctx.setLineCap(.round)
    ctx.setLineJoin(.round)
    // Head: slim rounded triangle pointing right.
    let head = CGMutablePath()
    head.move(to: P(370, iconY - 10.5))
    head.addLine(to: P(392, iconY))
    head.addLine(to: P(370, iconY + 10.5))
    head.closeSubpath()
    ctx.addPath(head)
    ctx.setLineWidth(4)
    ctx.drawPath(using: .fillStroke)
    // Shaft: round-capped bar from the left icon toward the head.
    ctx.move(to: P(269, iconY))
    ctx.addLine(to: P(374, iconY))
    ctx.setLineWidth(4)
    ctx.strokePath()

    // 5. Quiet install hint inside the bottom of the panel: secondary #a4a4a4, no pill.
    let hint = makeLine("Drag Splice to Applications to install", font: regular, color: textSecondary)
    let hintBaseline = hintCenterY + CTFontGetCapHeight(regular) / 2
    draw(hint, x: (W - lineWidth(hint)) / 2, baselineTop: hintBaseline, in: ctx)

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
