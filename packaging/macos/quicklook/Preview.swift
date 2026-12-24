import QuickLookUI
import SceneKit

@objc(Preview)
final class Preview: NSViewController, QLPreviewingController {
    private let canvas = SCNView()
    private let drawing = DrawingView()
    private var current: URL?

    override func loadView() {
        preferredContentSize = NSSize(width: 720, height: 540)
        canvas.backgroundColor = .windowBackgroundColor
        canvas.antialiasingMode = .multisampling4X
        canvas.allowsCameraControl = true
        canvas.defaultCameraController.worldUp = SCNVector3(0, 0, 1)
        view = canvas
    }

    func preparePreviewOfFile(at url: URL, completionHandler complete: @escaping (Error?) -> Void) {
        current = url
        canvas.scene = nil
        drawing.removeFromSuperview()
        drawing.profile = nil
        if ["dxf", "svg"].contains(url.pathExtension.lowercased()) {
            DispatchQueue.global(qos: .userInitiated).async {
                let result = Result { try Drawing(url: url) }
                DispatchQueue.main.async {
                    guard self.current == url else { return complete(CocoaError(.userCancelled)) }
                    do {
                        self.drawing.profile = try result.get()
                        self.drawing.frame = self.canvas.bounds
                        self.drawing.autoresizingMask = [.width, .height]
                        self.canvas.addSubview(self.drawing)
                        complete(nil)
                    } catch { complete(error) }
                }
            }
            return
        }
        DispatchQueue.global(qos: .userInitiated).async {
            let result = Result { try Model(url: url) }
            DispatchQueue.main.async {
                guard self.current == url else { return complete(CocoaError(.userCancelled)) }
                do {
                    let model = try result.get()
                    self.canvas.scene = model.scene
                    self.canvas.pointOfView = model.camera
                    complete(nil)
                } catch {
                    complete(error)
                }
            }
        }
    }
}
