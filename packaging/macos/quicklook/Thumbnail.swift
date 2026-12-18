import QuickLookThumbnailing
import SceneKit

@objc(Thumbnail)
final class Thumbnail: QLThumbnailProvider {
    override func provideThumbnail(for request: QLFileThumbnailRequest,
        _ handler: @escaping (QLThumbnailReply?, Error?) -> Void) {
        do {
            let model = try Model(url: request.fileURL)
            let renderer = SCNRenderer(device: nil, options: nil)
            renderer.scene = model.scene
            renderer.pointOfView = model.camera
            let side = min(request.maximumSize.width, request.maximumSize.height)
            let pixels = side * request.scale
            let image = renderer.snapshot(atTime: 0, with: CGSize(width: pixels, height: pixels),
                antialiasingMode: .multisampling4X)
            let size = CGSize(width: side, height: side)
            handler(QLThumbnailReply(contextSize: size, currentContextDrawing: {
                image.draw(in: CGRect(origin: .zero, size: size))
                return true
            }), nil)
        } catch {
            handler(nil, error)
        }
    }
}
