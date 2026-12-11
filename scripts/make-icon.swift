// Draws the PJ-books app icon and writes apps/macos/Resources/AppIcon.icns.
//
//   swift scripts/make-icon.swift            (needs only the Command Line Tools)
//
// A rounded-square tile in the macOS icon grid (824 pt on a 1024 pt canvas): a row of
// book spines on a wooden shelf, the tallest one carrying a "PJ" monogram.
import AppKit

let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
let output = root.appendingPathComponent("apps/macos/Resources/AppIcon.icns")

func color(_ hex: UInt32, _ alpha: CGFloat = 1) -> NSColor {
    NSColor(
        srgbRed: CGFloat((hex >> 16) & 0xFF) / 255, green: CGFloat((hex >> 8) & 0xFF) / 255,
        blue: CGFloat(hex & 0xFF) / 255, alpha: alpha)
}

func drawIcon(in context: CGContext) {
    // Tile, with the soft drop shadow macOS icons carry.
    let tile = CGRect(x: 100, y: 100, width: 824, height: 824)
    let tilePath = CGPath(roundedRect: tile, cornerWidth: 185, cornerHeight: 185, transform: nil)
    context.saveGState()
    context.setShadow(offset: CGSize(width: 0, height: -12), blur: 28, color: color(0x000000, 0.35).cgColor)
    context.addPath(tilePath)
    context.setFillColor(color(0x173252).cgColor)
    context.fillPath()
    context.restoreGState()

    context.saveGState()
    context.addPath(tilePath)
    context.clip()
    let background = CGGradient(
        colorsSpace: CGColorSpace(name: CGColorSpace.sRGB),
        colors: [color(0x2B5C8A).cgColor, color(0x132A47).cgColor] as CFArray, locations: [0, 1])!
    context.drawLinearGradient(background, start: CGPoint(x: 512, y: 924), end: CGPoint(x: 512, y: 100), options: [])
    // A warm glow behind the books.
    let glow = CGGradient(
        colorsSpace: CGColorSpace(name: CGColorSpace.sRGB),
        colors: [color(0xF6C66B, 0.30).cgColor, color(0xF6C66B, 0).cgColor] as CFArray, locations: [0, 1])!
    context.drawRadialGradient(glow, startCenter: CGPoint(x: 512, y: 560), startRadius: 0,
                               endCenter: CGPoint(x: 512, y: 560), endRadius: 430, options: [])

    // Shelf.
    let shelfTop: CGFloat = 300
    context.setFillColor(color(0x000000, 0.25).cgColor)
    context.fill(CGRect(x: 100, y: shelfTop - 70, width: 824, height: 30))
    let wood = CGGradient(
        colorsSpace: CGColorSpace(name: CGColorSpace.sRGB),
        colors: [color(0xD9A066).cgColor, color(0xA8693A).cgColor] as CFArray, locations: [0, 1])!
    context.saveGState()
    context.clip(to: CGRect(x: 100, y: shelfTop - 48, width: 824, height: 48))
    context.drawLinearGradient(wood, start: CGPoint(x: 0, y: shelfTop), end: CGPoint(x: 0, y: shelfTop - 48), options: [])
    context.restoreGState()

    // Books: (x, width, height, body colour, band colour). The PJ book is index 2.
    let books: [(CGFloat, CGFloat, CGFloat, UInt32, UInt32)] = [
        (232, 92, 360, 0xE4574B, 0xF7D9A8),
        (330, 74, 300, 0xF2B544, 0x8C4B1F),
        (410, 132, 470, 0xF4EBD9, 0x2B5C8A),
        (548, 82, 390, 0x35A79C, 0xF4EBD9),
    ]
    for (index, (x, width, height, body, band)) in books.enumerated() {
        let rect = CGRect(x: x, y: shelfTop, width: width, height: height)
        let path = CGPath(roundedRect: rect, cornerWidth: 14, cornerHeight: 14, transform: nil)
        context.saveGState()
        context.setShadow(offset: CGSize(width: 6, height: -4), blur: 10, color: color(0x000000, 0.30).cgColor)
        context.addPath(path)
        context.setFillColor(color(body).cgColor)
        context.fillPath()
        context.restoreGState()
        context.saveGState()
        context.addPath(path)
        context.clip()
        // Spine shading: lighter on the left edge, darker on the right.
        let shade = CGGradient(
            colorsSpace: CGColorSpace(name: CGColorSpace.sRGB),
            colors: [color(0xFFFFFF, 0.22).cgColor, color(0xFFFFFF, 0).cgColor, color(0x000000, 0.18).cgColor] as CFArray,
            locations: [0, 0.35, 1])!
        context.drawLinearGradient(shade, start: CGPoint(x: x, y: 0), end: CGPoint(x: x + width, y: 0), options: [])
        context.setFillColor(color(band).cgColor)
        let bandHeight: CGFloat = index == 2 ? 26 : 18
        context.fill(CGRect(x: x, y: shelfTop + height * 0.80, width: width, height: bandHeight))
        context.fill(CGRect(x: x, y: shelfTop + height * 0.12, width: width, height: bandHeight))
        context.restoreGState()
    }

    // A book leaning on the row: it pivots on its bottom-left corner and its top-left
    // corner rests against the teal spine (right edge at x = 630).
    context.saveGState()
    context.translateBy(x: 732, y: shelfTop)
    context.rotate(by: 0.33)
    let leaning = CGRect(x: 0, y: 0, width: 84, height: 330)
    let leaningPath = CGPath(roundedRect: leaning, cornerWidth: 14, cornerHeight: 14, transform: nil)
    context.setShadow(offset: CGSize(width: 6, height: -4), blur: 10, color: color(0x000000, 0.30).cgColor)
    context.addPath(leaningPath)
    context.setFillColor(color(0x7A5BC7).cgColor)
    context.fillPath()
    context.setShadow(offset: .zero, blur: 0, color: nil)
    context.addPath(leaningPath)
    context.clip()
    context.setFillColor(color(0xF2B544).cgColor)
    context.fill(CGRect(x: 0, y: 260, width: 84, height: 18))
    context.fill(CGRect(x: 0, y: 44, width: 84, height: 18))
    context.restoreGState()

    // "PJ" monogram on the tall cream spine.
    let font = NSFont(name: "Georgia-Bold", size: 92) ?? NSFont.boldSystemFont(ofSize: 92)
    let text = NSAttributedString(string: "PJ", attributes: [.font: font, .foregroundColor: color(0x173252)])
    let size = text.size()
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
    text.draw(at: CGPoint(x: 410 + (132 - size.width) / 2, y: shelfTop + 470 * 0.45 - size.height / 2))
    NSGraphicsContext.restoreGraphicsState()

    // Gloss on the tile's upper half.
    let gloss = CGGradient(
        colorsSpace: CGColorSpace(name: CGColorSpace.sRGB),
        colors: [color(0xFFFFFF, 0.10).cgColor, color(0xFFFFFF, 0).cgColor] as CFArray, locations: [0, 1])!
    context.drawLinearGradient(gloss, start: CGPoint(x: 512, y: 924), end: CGPoint(x: 512, y: 560), options: [])
    context.restoreGState()
}

func png(pixels: Int) -> Data {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil, pixelsWide: pixels, pixelsHigh: pixels, bitsPerSample: 8, samplesPerPixel: 4,
        hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    let context = NSGraphicsContext(bitmapImageRep: rep)!.cgContext
    context.scaleBy(x: CGFloat(pixels) / 1024, y: CGFloat(pixels) / 1024)
    context.interpolationQuality = .high
    drawIcon(in: context)
    return rep.representation(using: .png, properties: [:])!
}

let iconset = FileManager.default.temporaryDirectory.appendingPathComponent("AppIcon-\(getpid()).iconset")
try? FileManager.default.removeItem(at: iconset)
try FileManager.default.createDirectory(at: iconset, withIntermediateDirectories: true)
for points in [16, 32, 128, 256, 512] {
    try png(pixels: points).write(to: iconset.appendingPathComponent("icon_\(points)x\(points).png"))
    try png(pixels: points * 2).write(to: iconset.appendingPathComponent("icon_\(points)x\(points)@2x.png"))
}
if let preview = CommandLine.arguments.dropFirst().first {
    try png(pixels: 1024).write(to: URL(fileURLWithPath: preview))
}
let iconutil = Process()
iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
iconutil.arguments = ["-c", "icns", iconset.path, "-o", output.path]
try iconutil.run()
iconutil.waitUntilExit()
try? FileManager.default.removeItem(at: iconset)
guard iconutil.terminationStatus == 0 else { fatalError("iconutil failed") }
print("wrote \(output.path)")
