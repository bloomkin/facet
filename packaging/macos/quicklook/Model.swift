import SceneKit

final class Model {
    let scene = SCNScene()
    let camera = SCNNode()

    init(url: URL) throws {
        let root = scene.rootNode
        let loaded = url.withUnsafeFileSystemRepresentation { path in
            facet_load_mesh(path, Unmanaged.passUnretained(root).toOpaque()) {
                context, vertices, count, indices, length in
                let data = Data(bytes: vertices!, count: count * 40)
                func source(_ semantic: SCNGeometrySource.Semantic, _ offset: Int, _ size: Int) -> SCNGeometrySource {
                    SCNGeometrySource(data: data, semantic: semantic, vectorCount: count,
                        usesFloatComponents: true, componentsPerVector: size, bytesPerComponent: 4,
                        dataOffset: offset, dataStride: 40)
                }
                // STL vertices are already in triangle order. SceneKit uses implicit indices for nil.
                let indexData = length == 0 ? nil : Data(bytes: indices!, count: length * 4)
                let triangles = SCNGeometryElement(data: indexData, primitiveType: .triangles,
                    primitiveCount: (length == 0 ? count : length) / 3, bytesPerIndex: 4)
                let geometry = SCNGeometry(sources: [
                    source(.vertex, 0, 3), source(.normal, 12, 3), source(.color, 24, 4)
                ], elements: [triangles])
                let material = SCNMaterial()
                material.isDoubleSided = true
                material.lightingModel = .blinn
                material.specular.contents = NSColor(white: 0.18, alpha: 1)
                geometry.materials = [material]
                Unmanaged<SCNNode>.fromOpaque(context!).takeUnretainedValue().geometry = geometry
            }
        }
        guard loaded else { throw CocoaError(.fileReadCorruptFile) }
        camera.camera = SCNCamera()
        camera.camera?.usesOrthographicProjection = true
        camera.camera?.orthographicScale = 1.12
        camera.camera?.zNear = 0.01
        camera.position = SCNVector3(3, -4, 3)
        camera.look(at: SCNVector3Zero, up: SCNVector3(0, 0, 1), localFront: SCNVector3(0, 0, -1))
        root.addChildNode(camera)

        func light(_ type: SCNLight.LightType, _ intensity: CGFloat, _ position: SCNVector3) {
            let node = SCNNode()
            node.light = SCNLight()
            node.light?.type = type
            node.light?.intensity = intensity
            node.position = position
            node.look(at: SCNVector3Zero)
            camera.addChildNode(node)
        }
        light(.ambient, 340, SCNVector3Zero)
        light(.directional, 880, SCNVector3(-3, 5, 4))
        light(.directional, 390, SCNVector3(4, 1, 2))
    }
}
