// Renders an SVG to a square PNG with a transparent background.
// Usage: swift scripts/svg2png.swift in.svg out.png 1024
// (Quick Look thumbnails, used before, paint an opaque white background.)
import AppKit
let args = CommandLine.arguments
guard args.count == 4, let size = Int(args[3]), let img = NSImage(contentsOfFile: args[1]) else { fputs("usage: svg2png in.svg out.png size\n", stderr); exit(1) }
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.saveGraphicsState()
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
NSColor.clear.set()
NSRect(x: 0, y: 0, width: size, height: size).fill()
img.draw(in: NSRect(x: 0, y: 0, width: size, height: size))
NSGraphicsContext.restoreGraphicsState()
try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: args[2]))
