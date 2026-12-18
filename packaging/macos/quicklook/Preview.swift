import QuickLookUI
import SceneKit

@objc(Preview)
final class Preview: NSViewController, QLPreviewingController {
    private let canvas = SCNView()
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
