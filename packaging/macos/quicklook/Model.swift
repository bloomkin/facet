import SceneKit

final class Model {
    let scene = SCNScene()
    let camera = SCNNode()

    private static func wrap(_ mode: UInt32) -> SCNWrapMode {
        switch mode {
        case 33071: return .clamp
        case 33648: return .mirror
        default: return .repeat
        }
    }

    init(url: URL) throws {
        let root = scene.rootNode
        let loaded = url.withUnsafeFileSystemRepresentation { path in
            facet_load_mesh(path, Unmanaged.passUnretained(root).toOpaque()) {
                context, vertices, count, indices, length, uv, surfaces, runs in
                let data = Data(bytes: vertices!, count: count * 40)
                func source(_ semantic: SCNGeometrySource.Semantic, _ offset: Int, _ size: Int) -> SCNGeometrySource {
                    SCNGeometrySource(data: data, semantic: semantic, vectorCount: count,
                        usesFloatComponents: true, componentsPerVector: size, bytesPerComponent: 4,
                        dataOffset: offset, dataStride: 40)
                }
                var sources = [source(.vertex, 0, 3), source(.normal, 12, 3), source(.color, 24, 4)]
                var elements = [SCNGeometryElement]()
                var materials = [SCNMaterial]()
                if runs > 0 {
                    sources.append(SCNGeometrySource(data: Data(bytes: uv!, count: count * 8),
                        semantic: .texcoord, vectorCount: count, usesFloatComponents: true,
                        componentsPerVector: 2, bytesPerComponent: 4, dataOffset: 0, dataStride: 8))
                }
                var images = [UnsafePointer<UInt8>: CGImage]()
                for i in 0..<max(1, runs) {
                    let surface = runs == 0 ? nil : surfaces![i]
                    let start = Int(surface?.start ?? 0)
                    let size = surface.map { Int($0.count) } ?? length
                    // STL uses implicit triangle indices.
                    let indexData = size == 0 ? nil : Data(bytes: indices! + start, count: size * 4)
                    elements.append(SCNGeometryElement(data: indexData, primitiveType: .triangles,
                        primitiveCount: (size == 0 ? count : size) / 3, bytesPerIndex: 4))
                    let material = SCNMaterial()
                    material.isDoubleSided = true
                    material.lightingModel = .blinn
                    material.specular.contents = NSColor(white: 0.18, alpha: 1)
                    if let surface, let pixels = surface.pixels {
                        if images[pixels] == nil {
                            let w = Int(surface.width), h = Int(surface.height)
                            let bytes = Data(bytes: pixels, count: w * h * 4)
                            images[pixels] = CGImage(width: w, height: h, bitsPerComponent: 8,
                                bitsPerPixel: 32, bytesPerRow: w * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                                bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
                                provider: CGDataProvider(data: bytes as CFData)!, decode: nil,
                                shouldInterpolate: true, intent: .defaultIntent)
                        }
                        material.diffuse.contents = images[pixels]
                        material.diffuse.wrapS = Model.wrap(surface.wrap.0)
                        material.diffuse.wrapT = Model.wrap(surface.wrap.1)
                    }
                    materials.append(material)
                }
                let geometry = SCNGeometry(sources: sources, elements: elements)
                geometry.materials = materials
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
