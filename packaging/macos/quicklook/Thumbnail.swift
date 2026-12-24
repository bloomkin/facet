import QuickLookThumbnailing
import SceneKit

@objc(Thumbnail)
final class Thumbnail: QLThumbnailProvider {
    override func provideThumbnail(for request: QLFileThumbnailRequest,
        _ handler: @escaping (QLThumbnailReply?, Error?) -> Void) {
        do {
            let side = min(request.maximumSize.width, request.maximumSize.height)
            let image: NSImage
            switch request.fileURL.pathExtension.lowercased() {
            case "dxf", "svg":
                let drawing = try Drawing(url: request.fileURL)
                handler(QLThumbnailReply(contextSize: request.maximumSize, drawing: { context in
                    // Quick Look allocates the bitmap in pixels, including the display scale.
                    drawing.draw(in: context, size: CGSize(width: context.width, height: context.height))
                    return true
                }), nil)
                return
            case "sldprt", "sldasm":
                image = try solidWorksPreview(request.fileURL)
            default:
                let model = try Model(url: request.fileURL)
                let renderer = SCNRenderer(device: nil, options: nil)
                renderer.scene = model.scene
                renderer.pointOfView = model.camera
                let pixels = side * request.scale
                image = renderer.snapshot(atTime: 0, with: CGSize(width: pixels, height: pixels),
                    antialiasingMode: .multisampling4X)
            }
            let scale = side / max(image.size.width, image.size.height)
            let size = CGSize(width: image.size.width * scale, height: image.size.height * scale)
            handler(QLThumbnailReply(contextSize: size, currentContextDrawing: {
                image.draw(in: CGRect(origin: .zero, size: size))
                return true
            }), nil)
        } catch {
            handler(nil, error)
        }
    }

    private func solidWorksPreview(_ url: URL) throws -> NSImage {
        let data = NSMutableData()
        let loaded = url.withUnsafeFileSystemRepresentation { path in
            facet_solidworks_preview(path, Unmanaged.passUnretained(data).toOpaque()) {
                context, bytes, count in
                Unmanaged<NSMutableData>.fromOpaque(context!).takeUnretainedValue().append(bytes!, length: count)
            }
        }
        guard loaded, let image = NSImage(data: data as Data), image.isValid,
            image.size.width > 0, image.size.height > 0 else {
            throw CocoaError(.fileReadCorruptFile)
        }
        return image
    }
}
