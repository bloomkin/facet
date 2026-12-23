import AppKit

// Reuse the normalized segment pairs from Facet. Keep vector paths so zooming
// and Retina thumbnails never magnify a rasterized preview.
final class Drawing {
    private var strokes: [(CGColor, CGMutablePath)] = []
    private var bounds = CGRect.null

    init(url: URL) throws {
        let loaded = url.withUnsafeFileSystemRepresentation { path in
            facet_load_mesh(path, Unmanaged.passUnretained(self).toOpaque()) {
                context, vertices, count, _, _, _, _, _ in
                let drawing = Unmanaged<Drawing>.fromOpaque(context!).takeUnretainedValue()
                let data = vertices!
                var previous: SIMD3<Float>?
                for i in stride(from: 0, to: count * 10, by: 20) {
                    let rgb = SIMD3(data[i+6], data[i+7], data[i+8])
                    if rgb != previous {
                        previous = rgb
                        let r = CGFloat(rgb.x), g = CGFloat(rgb.y), b = CGFloat(rgb.z)
                        let scale = min(1, 0.32 / max(0.01, 0.213*r + 0.715*g + 0.072*b))
                        let color = CGColor(red: sqrt(r*scale), green: sqrt(g*scale), blue: sqrt(b*scale), alpha: 1)
                        drawing.strokes.append((color, CGMutablePath()))
                    }
                    let stroke = drawing.strokes.last!.1
                    stroke.move(to: CGPoint(x: CGFloat(data[i]), y: CGFloat(data[i+1])))
                    stroke.addLine(to: CGPoint(x: CGFloat(data[i+10]), y: CGFloat(data[i+11])))
                }
            }
        }
        guard loaded else { throw CocoaError(.fileReadCorruptFile) }
        for (_, path) in strokes { bounds = bounds.union(path.boundingBox) }
    }

    func draw(in context: CGContext, size: CGSize, zoom: CGFloat = 1, offset: CGPoint = .zero) {
        context.saveGState()
        defer { context.restoreGState() }
        context.setFillColor(CGColor(gray: 0.98, alpha: 1))
        context.fill(CGRect(origin: .zero, size: size))
        let scale = 0.91 * zoom * min(size.width / bounds.width, size.height / bounds.height)
        context.translateBy(x: size.width/2 + offset.x, y: size.height/2 + offset.y)
        context.scaleBy(x: scale, y: scale)
        context.translateBy(x: -bounds.midX, y: -bounds.midY)
        context.setLineWidth(1 / scale)
        context.setLineCap(.round)
        for (color, path) in strokes {
            context.setStrokeColor(color)
            context.addPath(path)
            context.strokePath()
        }
    }
}

final class DrawingView: NSView {
    var profile: Drawing? { didSet { zoom = 1; offset = .zero; needsDisplay = true } }
    private var zoom: CGFloat = 1
    private var offset = CGPoint.zero

    override func draw(_ dirtyRect: NSRect) {
        guard let context = NSGraphicsContext.current?.cgContext else { return }
        profile?.draw(in: context, size: bounds.size, zoom: zoom, offset: offset)
    }

    private func pan(_ dx: CGFloat, _ dy: CGFloat) {
        offset.x += dx
        offset.y += dy
        needsDisplay = true
    }

    private func magnify(_ event: NSEvent, by factor: CGFloat) {
        let cursor = convert(event.locationInWindow, from: nil)
        let next = min(1000, max(0.1, zoom * factor))
        let delta = 1 - next / zoom
        zoom = next
        pan((cursor.x - bounds.midX - offset.x) * delta, (cursor.y - bounds.midY - offset.y) * delta)
    }

    override func mouseDown(with event: NSEvent) {
        if event.clickCount == 2 { zoom = 1; offset = .zero; needsDisplay = true }
    }
    override func mouseDragged(with event: NSEvent) { pan(event.deltaX, -event.deltaY) }
    override func magnify(with event: NSEvent) { magnify(event, by: 1 + event.magnification) }
    override func scrollWheel(with event: NSEvent) {
        if event.hasPreciseScrollingDeltas { pan(-event.scrollingDeltaX, -event.scrollingDeltaY) }
        else { magnify(event, by: exp(event.scrollingDeltaY * 0.12)) }
    }
}
