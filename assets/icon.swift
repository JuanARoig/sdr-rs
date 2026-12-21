// swift assets/icon.swift /path/to/SDRPlusPlus/root/res/icons/sdrpp.macos.png
// Use the original 1024-pixel coverage masks for both waves, including crossings.
// See docs/v0.9.0.md for artwork sources.
import AppKit
import Foundation

let src = URL(fileURLWithPath: CommandLine.arguments[1])
let template = NSBitmapImageRep(data: try Data(contentsOf:src))!
precondition(template.pixelsWide == 1024 && template.pixelsHigh == 1024 &&
             template.samplesPerPixel == 4 && template.bitsPerPixel == 32)
let bytes = template.bitmapData!
let teal = [0.0, 73, 77]
let gold = [255.0, 203, 23]
let blue = [7.0, 181, 243]
for y in 0..<1024 {
    for x in 0..<1024 {
        let i = y*template.bytesPerRow + x*4
        if bytes[i+3] == 0 { continue }
        if bytes[i+3] < 255 && bytes[i] == 0 && bytes[i+1] == 0 && bytes[i+2] == 0 {
            bytes[i+3] = 0
            continue
        }
        let r = Double(bytes[i]), b = Double(bytes[i+2])
        // The tile is #0088ff, the waves are #ffea00 and #002286.
        // White and its transitions to the tile have a red + blue sum above 255.
        let yellow = r+b > 256 ? 0 : r/255
        let navy = (y < 300 || y > 730) ? 0 : min(1-yellow,max(0,(255*(1-yellow)-b)/121))
        for c in 0...2 {
            let value = teal[c]*(1-yellow-navy) + gold[c]*yellow + blue[c]*navy
            bytes[i+c] = UInt8(clamping:Int(value.rounded()))
        }
    }
}
let background = NSImage(size:NSSize(width:1024,height:1024))
background.addRepresentation(template)
for size in [1024,256] {
    let bitmap = NSBitmapImageRep(bitmapDataPlanes:nil, pixelsWide:size, pixelsHigh:size,
        bitsPerSample:8, samplesPerPixel:4, hasAlpha:true, isPlanar:false,
        colorSpaceName:.deviceRGB, bytesPerRow:0, bitsPerPixel:0)!
    let context = NSGraphicsContext(bitmapImageRep:bitmap)!
    NSGraphicsContext.current = context
    context.imageInterpolation = .high
    let scale = CGFloat(size)/1024
    context.cgContext.scaleBy(x:scale,y:scale)
    background.draw(in:NSRect(x:0,y:0,width:1024,height:1024))
    NSImage(contentsOfFile:"assets/ferris-orig-noshadow.png")!.draw(in:
        NSRect(x:161,y:634,width:375,height:375*307.0/460.0))
    let path = size == 1024 ? "assets/receiver.png" : "assets/receiver-256.png"
    try bitmap.representation(using:.png,properties:[:])!.write(to:URL(fileURLWithPath:path))
}
