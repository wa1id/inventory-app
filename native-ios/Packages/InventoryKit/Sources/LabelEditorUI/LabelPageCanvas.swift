#if os(iOS)
import ImageIO
import InventoryStrings
import LabelEditor
import SwiftUI
import UIKit

/// The current page with the 4x6 frame over it (label-editor.md, "The editor"). One finger on the
/// frame moves it; pinching the frame scales it (aspect fixed); two fingers outside the frame
/// move and zoom the page. Geometry stays in crop space: ``CanvasLayout`` converts at the edge.
struct LabelPageCanvas: View {
    let model: LabelEditorModel
    @Environment(\.displayScale) private var displayScale
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    /// The page's zoom (1 = the whole page) and its offset from the centre, in view points.
    @State private var zoom: CGFloat = 1
    @State private var pan: CGSize = .zero
    @State private var panMode: PanMode = .none
    @State private var pinchMode: PinchMode = .none
    @State private var picture: LoadedPicture?
    @State private var pictureFailed = false

    enum PanMode { case none, frame, page }
    enum PinchMode { case none, frame, page }

    var body: some View {
        GeometryReader { proxy in
            let layout = CanvasLayout(size: proxy.size, page: model.pageSize, zoom: zoom, pan: pan)
            let frame = layout.viewRect(model.crop.rect)
            ZStack(alignment: .topLeading) {
                Color(.systemGroupedBackground)
                page(layout)
                LabelFrameShade(frame: frame)
                    .fill(Color.black.opacity(0.42), style: FillStyle(eoFill: true))
                    .allowsHitTesting(false)
                LabelFrameOutline(frame: frame, rotation: model.crop.rotation)
                    .allowsHitTesting(false)
                frameElement(frame)
                if zoom > 1.01 || abs(pan.width) + abs(pan.height) > 1 {
                    wholePageButton
                }
            }
            .clipped()
            .contentShape(Rectangle())
            .gesture(LabelCanvasPan { phase, location, delta, touches in
                pan(phase: phase, location: location, delta: delta, touches: touches, layout: layout)
            })
            .gesture(LabelCanvasPinch { phase, location, factor in
                pinch(phase: phase, location: location, factor: factor, layout: layout)
            })
            .task(id: PictureKey(page: model.crop.pageIndex, pixels: pixels(for: proxy.size))) {
                await loadPicture(pixels: pixels(for: proxy.size))
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("label-editor-canvas")
        .onChange(of: model.crop.pageIndex) {
            zoom = 1
            pan = .zero
        }
    }

    // MARK: The page

    @ViewBuilder
    private func page(_ layout: CanvasLayout) -> some View {
        let rect = layout.pageRect
        ZStack {
            Rectangle().fill(.white)
            if let picture, picture.page == model.crop.pageIndex {
                Image(decorative: picture.image.cgImage, scale: 1)
                    .resizable()
                    .interpolation(.high)
            } else if pictureFailed {
                Label(L10n.LabelEditor.Editor.pageFailed, systemImage: "exclamationmark.triangle")
                    .font(.footnote)
                    .foregroundStyle(Color(white: 0.3))
                    .multilineTextAlignment(.center)
                    .padding()
            } else {
                VStack(spacing: 8) {
                    ProgressView().tint(Color(white: 0.3))
                    Text(L10n.LabelEditor.Editor.loadingPage)
                        .font(.footnote)
                        .foregroundStyle(Color(white: 0.3))
                }
                .padding()
            }
        }
        .frame(width: max(rect.width, 1), height: max(rect.height, 1))
        .shadow(color: .black.opacity(0.18), radius: 6, y: 2)
        .position(x: rect.midX, y: rect.midY)
        .accessibilityHidden(true)
    }

    private var wholePageButton: some View {
        Button {
            withAnimation(reduceMotion ? nil : .snappy) {
                zoom = 1
                pan = .zero
            }
        } label: {
            Image(systemName: "arrow.down.right.and.arrow.up.left")
                .font(.body.weight(.semibold))
                .padding(10)
        }
        .buttonStyle(.glass)
        .padding(10)
        .accessibilityLabel(L10n.LabelEditor.Editor.wholePage)
        .accessibilityIdentifier("label-editor-whole-page")
    }

    // MARK: The frame for VoiceOver

    /// The frame as one adjustable element: swipe up or down changes the print size, the actions
    /// move it.
    private func frameElement(_ frame: CGRect) -> some View {
        let step = max(model.pageSize.width, model.pageSize.height) / 40
        let warnings = model.warnings.map(LabelEditorModel.text(for:))
        return Color.clear
            .frame(width: max(frame.width, 1), height: max(frame.height, 1))
            .position(x: frame.midX, y: frame.midY)
            .allowsHitTesting(false)
            .accessibilityElement()
            .accessibilityLabel(L10n.LabelEditor.Editor.frame)
            .accessibilityValue(([L10n.LabelEditor.Editor.printSize(percent: "\(model.scalePercent)")] + warnings).joined(separator: ", "))
            .accessibilityHint(L10n.LabelEditor.Editor.frameHint)
            .accessibilityAdjustableAction { direction in
                switch direction {
                case .increment: model.scale(by: 1 / 1.05)
                case .decrement: model.scale(by: 1.05)
                @unknown default: break
                }
            }
            .accessibilityAction(named: L10n.LabelEditor.Editor.moveUp) { model.move(by: CGSize(width: 0, height: -step)) }
            .accessibilityAction(named: L10n.LabelEditor.Editor.moveDown) { model.move(by: CGSize(width: 0, height: step)) }
            .accessibilityAction(named: L10n.LabelEditor.Editor.moveLeft) { model.move(by: CGSize(width: -step, height: 0)) }
            .accessibilityAction(named: L10n.LabelEditor.Editor.moveRight) { model.move(by: CGSize(width: step, height: 0)) }
            .accessibilityIdentifier("label-editor-frame")
    }

    // MARK: Gestures

    private func pan(phase: UIGestureRecognizer.State, location: CGPoint, delta: CGSize, touches: Int, layout: CanvasLayout) {
        switch phase {
        case .began:
            panMode = mode(touches: touches, at: location, layout: layout)
        case .changed:
            switch panMode {
            case .frame where touches == 1:
                let scale = layout.scale
                guard scale > 0 else { return }
                model.move(by: CGSize(width: delta.width / scale, height: delta.height / scale))
            case .page where touches == 2:
                pan.width += delta.width
                pan.height += delta.height
                pan = layout.clampedPan(pan)
            default:
                // A finger was added or lifted: decide again from here.
                panMode = mode(touches: touches, at: location, layout: layout)
            }
        default:
            panMode = .none
        }
    }

    private func mode(touches: Int, at location: CGPoint, layout: CanvasLayout) -> PanMode {
        let onFrame = layout.viewRect(model.crop.rect).insetBy(dx: -14, dy: -14).contains(location)
        switch touches {
        case 1: return onFrame ? .frame : .none
        case 2: return onFrame ? .none : .page
        default: return .none
        }
    }

    private func pinch(phase: UIGestureRecognizer.State, location: CGPoint, factor: CGFloat, layout: CanvasLayout) {
        switch phase {
        case .began:
            let onFrame = layout.viewRect(model.crop.rect).insetBy(dx: -14, dy: -14).contains(location)
            pinchMode = onFrame ? .frame : .page
            apply(factor: factor, at: location, layout: layout)
        case .changed:
            apply(factor: factor, at: location, layout: layout)
        default:
            pinchMode = .none
        }
    }

    private func apply(factor: CGFloat, at location: CGPoint, layout: CanvasLayout) {
        guard factor.isFinite, factor > 0 else { return }
        switch pinchMode {
        case .frame:
            model.scale(by: factor)
        case .page:
            let next = min(max(zoom * factor, 1), CanvasLayout.maxZoom)
            let applied = next / zoom
            // Keep the point under the fingers where it is.
            let center = CGPoint(x: layout.size.width / 2, y: layout.size.height / 2)
            let fromCenter = CGSize(width: location.x - center.x - pan.width, height: location.y - center.y - pan.height)
            zoom = next
            pan = CGSize(
                width: location.x - center.x - fromCenter.width * applied,
                height: location.y - center.y - fromCenter.height * applied
            )
            pan = CanvasLayout(size: layout.size, page: layout.page, zoom: zoom, pan: pan).clampedPan(pan)
        case .none:
            break
        }
    }

    // MARK: The picture

    struct PictureKey: Hashable {
        let page: Int
        let pixels: Int
    }

    struct LoadedPicture {
        let page: Int
        let image: DecodedPicture
    }

    /// Sized to the screen (half again for zooming), at most 2048 (label-editor.md).
    private func pixels(for size: CGSize) -> Int {
        LabelPagePreviews.pixels(forLongSide: max(size.width, size.height) * 1.5, scale: displayScale)
    }

    private func loadPicture(pixels: Int) async {
        let page = model.crop.pageIndex
        if picture?.page != page { pictureFailed = false }
        do throws(LabelEditorFailure) {
            let data = try await model.pagePicture(pageIndex: page, pixels: pixels)
            guard let image = await DecodedPicture.decode(data) else {
                pictureFailed = picture?.page != page
                return
            }
            guard !Task.isCancelled else { return }
            picture = LoadedPicture(page: page, image: image)
            pictureFailed = false
        } catch {
            guard !Task.isCancelled else { return }
            if picture?.page != page { pictureFailed = true }
        }
    }
}

/// Converts between crop space (points of the page) and the canvas.
struct CanvasLayout {
    static let padding: CGFloat = 16
    static let maxZoom: CGFloat = 6

    let size: CGSize
    let page: CGSize
    let zoom: CGFloat
    let pan: CGSize

    /// View points per crop-space point.
    var scale: CGFloat {
        guard page.width > 0, page.height > 0 else { return 0 }
        let base = min((size.width - 2 * Self.padding) / page.width, (size.height - 2 * Self.padding) / page.height)
        return max(base, 0) * zoom
    }

    /// Where the page is drawn.
    var pageRect: CGRect {
        let width = page.width * scale
        let height = page.height * scale
        return CGRect(
            x: size.width / 2 + pan.width - width / 2,
            y: size.height / 2 + pan.height - height / 2,
            width: width,
            height: height
        )
    }

    /// A crop-space rectangle on the canvas.
    func viewRect(_ rect: CGRect) -> CGRect {
        let origin = pageRect.origin
        return CGRect(x: origin.x + rect.minX * scale, y: origin.y + rect.minY * scale, width: rect.width * scale, height: rect.height * scale)
    }

    /// The page may move until its edge reaches the canvas's middle, never out of sight.
    func clampedPan(_ pan: CGSize) -> CGSize {
        let limitX = max(page.width * scale / 2, 0)
        let limitY = max(page.height * scale / 2, 0)
        return CGSize(width: min(max(pan.width, -limitX), limitX), height: min(max(pan.height, -limitY), limitY))
    }
}

/// Everything but the frame, shaded.
struct LabelFrameShade: Shape {
    let frame: CGRect

    func path(in rect: CGRect) -> Path {
        var path = Path(rect)
        path.addRect(frame)
        return path
    }
}

/// The frame's outline, and a bar on the side that becomes the label's top.
struct LabelFrameOutline: View {
    let frame: CGRect
    let rotation: LabelRotation

    var body: some View {
        ZStack {
            Path { $0.addRect(frame) }
                .stroke(Color.white, lineWidth: 4)
            Path { $0.addRect(frame) }
                .stroke(Color.accentColor, lineWidth: 2)
            Path { path in
                let (a, b) = topEdge
                path.move(to: a)
                path.addLine(to: b)
            }
            .stroke(Color.accentColor, style: StrokeStyle(lineWidth: 6, lineCap: .round))
        }
    }

    /// The label's top edge on the page (render.md, `label_to_page`): the frame's top upright,
    /// its left edge turned 90, its bottom turned 180, its right edge turned 270; drawn as a short
    /// bar in the middle of that edge.
    private var topEdge: (CGPoint, CGPoint) {
        let inset: CGFloat = 3
        switch rotation {
        case .none:
            let y = frame.minY + inset
            return (CGPoint(x: frame.midX - frame.width / 6, y: y), CGPoint(x: frame.midX + frame.width / 6, y: y))
        case .quarter:
            let x = frame.minX + inset
            return (CGPoint(x: x, y: frame.midY - frame.height / 6), CGPoint(x: x, y: frame.midY + frame.height / 6))
        case .half:
            let y = frame.maxY - inset
            return (CGPoint(x: frame.midX - frame.width / 6, y: y), CGPoint(x: frame.midX + frame.width / 6, y: y))
        case .threeQuarters:
            let x = frame.maxX - inset
            return (CGPoint(x: x, y: frame.midY - frame.height / 6), CGPoint(x: x, y: frame.midY + frame.height / 6))
        }
    }
}

/// A PNG from the server, decoded off the main actor.
struct DecodedPicture: @unchecked Sendable {
    let cgImage: CGImage

    /// The picture, at most `maxPixels` on its long side when given (thumbnails).
    static func decode(_ data: Data, maxPixels: Int? = nil) async -> DecodedPicture? {
        await Task.detached(priority: .userInitiated) {
            guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
            let image: CGImage?
            if let maxPixels {
                let options: [CFString: Any] = [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceThumbnailMaxPixelSize: maxPixels,
                    kCGImageSourceShouldCacheImmediately: true,
                ]
                image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
            } else {
                image = CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
            }
            return image.map(DecodedPicture.init(cgImage:))
        }.value
    }
}

// MARK: UIKit gestures (two fingers can only be told apart there)

/// One or two fingers moving: reports each step's movement (not the total), the touches, and
/// where they are.
struct LabelCanvasPan: UIGestureRecognizerRepresentable {
    let handle: @MainActor (UIGestureRecognizer.State, CGPoint, CGSize, Int) -> Void

    func makeUIGestureRecognizer(context: Context) -> UIPanGestureRecognizer {
        let recognizer = UIPanGestureRecognizer()
        recognizer.minimumNumberOfTouches = 1
        recognizer.maximumNumberOfTouches = 2
        recognizer.delegate = context.coordinator
        return recognizer
    }

    func handleUIGestureRecognizerAction(_ recognizer: UIPanGestureRecognizer, context: Context) {
        let translation = recognizer.translation(in: recognizer.view)
        recognizer.setTranslation(.zero, in: recognizer.view)
        let touches = recognizer.numberOfTouches
        // A finger added or lifted moves the centroid: that step is not a movement.
        let delta = touches == context.coordinator.touches ? CGSize(width: translation.x, height: translation.y) : .zero
        context.coordinator.touches = touches
        handle(recognizer.state, context.converter.localLocation, delta, touches)
    }

    func makeCoordinator(converter: CoordinateSpaceConverter) -> LabelCanvasGestureCoordinator {
        LabelCanvasGestureCoordinator()
    }
}

/// Two fingers pinching: reports each step's factor (not the total) and the centroid.
struct LabelCanvasPinch: UIGestureRecognizerRepresentable {
    let handle: @MainActor (UIGestureRecognizer.State, CGPoint, CGFloat) -> Void

    func makeUIGestureRecognizer(context: Context) -> UIPinchGestureRecognizer {
        let recognizer = UIPinchGestureRecognizer()
        recognizer.delegate = context.coordinator
        return recognizer
    }

    func handleUIGestureRecognizerAction(_ recognizer: UIPinchGestureRecognizer, context: Context) {
        let factor = recognizer.scale
        recognizer.scale = 1
        handle(recognizer.state, context.converter.localLocation, factor)
    }

    func makeCoordinator(converter: CoordinateSpaceConverter) -> LabelCanvasGestureCoordinator {
        LabelCanvasGestureCoordinator()
    }
}

/// Lets the pan and the pinch run together (moving and zooming the page at once).
final class LabelCanvasGestureCoordinator: NSObject, UIGestureRecognizerDelegate {
    var touches = 0

    func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
        true
    }
}
#endif
