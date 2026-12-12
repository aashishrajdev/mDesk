import AVFoundation
import SwiftUI

/// This device as one more screen of a computer: full of its picture, and touchable.
struct ExtraScreen: View {
    let device: Device
    @Environment(\.displayScale) private var scale
    @State private var typing = false
    private var desk: Desk { .shared }

    var body: some View {
        GeometryReader { space in
            let size = CGSize(width: space.size.width * scale, height: space.size.height * scale)
            ZStack {
                Color.black
                Glass(label: "Screen of \(device.name)", picture: desk.picture ?? size, send: send)
                    .opacity(desk.picture == nil ? 0 : 1)
                notes
                Keyboard(on: $typing, label: "Type on \(device.name)", text: { send($0 == "\n" ? .keys([enter]) : .text($0)) },
                         backspace: { send(.keys([backspace])) })
                    .frame(width: 1, height: 1).accessibilityHidden(true)
            }
            .overlay(alignment: .bottomTrailing) { options }
            // Again when this device turns, or the link comes back.
            .task(id: [size.width, size.height, device.linked ? 1 : 0, desk.refused == nil ? 1 : 0]) { await ask(size) }
        }
        .ignoresSafeArea()
        .statusBarHidden().persistentSystemOverlays(.hidden).defersSystemGestures(on: .all)
        .foregroundStyle(Color.ink).tint(.signal)
        .onDisappear {
            (desk.picture, desk.refused) = (nil, nil)
            Task { await desk.extend(device, nil) }
        }
    }

    /// Until there is a picture. It also comes back by itself this way.
    private func ask(_ size: CGSize) async {
        guard device.linked, desk.refused == nil else { return }
        repeat {
            await desk.extend(device, size)
            repeat { try? await Task.sleep(for: .seconds(1.5)) } while desk.picture != nil && !Task.isCancelled
        } while !Task.isCancelled
    }

    private func send(_ act: Act?) { desk.act(device, act) }

    @ViewBuilder private var notes: some View {
        VStack(spacing: 12) {
            if let refused = desk.refused {
                Note(refused)
                Button("Try again") { desk.refused = nil }.buttonStyle(.primary)
                Button("Done") { desk.extending = nil }.buttonStyle(.plainer)
            } else if !device.linked {
                Note("\(device.name) is not connected. The screen comes back with the link.")
            } else if desk.picture == nil {
                ProgressView().tint(.white).controlSize(.large).accessibilityLabel("Getting the screen")
            } else if desk.blocked.contains(device.fingerprint) {
                Note("\(device.name) has to allow touches first. On it, open mDesk, click this device, then Open System Settings.")
            }
        }
        .frame(maxWidth: 420).padding(24)
    }

    /// In the corner where a computer has the least to show.
    private var options: some View {
        Menu {
            Button("Keyboard", systemImage: "keyboard") { typing = true }
            Button("Stop being a screen", systemImage: "xmark") { desk.extending = nil }
        } label: {
            Image("Logo").resizable().frame(width: 32, height: 32).clipShape(.rect(cornerRadius: 8)).padding(8)
        }
        .opacity(0.6).padding(8).accessibilityLabel("Screen options")
    }
}

/// Puts the pictures of the extra screen on the layer that is there. The core calls it on its own threads.
final class Player: @unchecked Sendable {
    static let shared = Player()
    private let lock = NSLock()
    private var format: CMVideoFormatDescription?
    private weak var renderer: AVSampleBufferVideoRenderer?

    func use(_ renderer: AVSampleBufferVideoRenderer) {
        lock.withLock { self.renderer = renderer }
    }

    /// H.264 with start codes. Empty when the screen is gone.
    func show(_ data: UnsafeBufferPointer<UInt8>, key: Bool) {
        lock.withLock {
            guard !data.isEmpty else {
                format = nil
                return tell(nil)
            }
            let units = Self.units(data)
            if key {
                let sets = units.filter { [7, 8].contains($0[$0.startIndex] & 31) }.map { Array($0) }
                format = Self.format(sets) ?? format
            }
            guard let format, let renderer, let sample = Self.sample(units, format, key: key) else { return }
            if renderer.status == .failed || renderer.requiresFlushToResumeDecoding {
                renderer.flush()
                if !key { return tell(nil) } // asks for a whole one
            }
            renderer.enqueue(sample)
            if key {
                let size = CMVideoFormatDescriptionGetDimensions(format)
                tell(CGSize(width: Int(size.width), height: Int(size.height)))
            }
        }
    }

    private func tell(_ size: CGSize?) {
        DispatchQueue.main.async { if Desk.shared.picture != size { Desk.shared.picture = size } }
    }

    /// What is between the start codes, which have two or three zeros.
    static func units(_ data: UnsafeBufferPointer<UInt8>) -> [Slice<UnsafeBufferPointer<UInt8>>] {
        var starts: [(code: Int, unit: Int)] = [], i = 0
        while i + 3 < data.count {
            if data[i + 2] > 1 { i += 3 } else if data[i] == 0, data[i + 1] == 0, data[i + 2] == 1 {
                starts.append((i > 0 && data[i - 1] == 0 ? i - 1 : i, i + 3))
                i += 3
            } else { i += 1 }
        }
        return starts.indices.map { n in data[starts[n].unit..<(n + 1 < starts.count ? starts[n + 1].code : data.count)] }
    }

    private static func format(_ sets: [[UInt8]]) -> CMVideoFormatDescription? {
        // They have to stay where they are until the call is over.
        let copies = sets.map { set in
            let copy = UnsafeMutablePointer<UInt8>.allocate(capacity: set.count)
            copy.initialize(from: set, count: set.count)
            return copy
        }
        defer { copies.forEach { $0.deallocate() } }
        var format: CMVideoFormatDescription?
        CMVideoFormatDescriptionCreateFromH264ParameterSets(
            allocator: nil, parameterSetCount: sets.count, parameterSetPointers: copies.map { UnsafePointer($0) },
            parameterSetSizes: sets.map(\.count), nalUnitHeaderLength: 4, formatDescriptionOut: &format
        )
        return format
    }

    /// With lengths in place of start codes, the way Apple's decoder wants it, to be shown at once.
    private static func sample(_ units: [Slice<UnsafeBufferPointer<UInt8>>], _ format: CMVideoFormatDescription, key: Bool) -> CMSampleBuffer? {
        var bytes = Data()
        for unit in units where ![7, 8].contains(unit[unit.startIndex] & 31) {
            withUnsafeBytes(of: UInt32(unit.count).bigEndian) { bytes.append(contentsOf: $0) }
            bytes.append(UnsafeBufferPointer(rebasing: unit))
        }
        var block: CMBlockBuffer?, sample: CMSampleBuffer?, size = bytes.count
        guard size > 0, CMBlockBufferCreateWithMemoryBlock(
            allocator: nil, memoryBlock: nil, blockLength: size, blockAllocator: nil, customBlockSource: nil,
            offsetToData: 0, dataLength: size, flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block
        ) == noErr, let block else { return nil }
        _ = bytes.withUnsafeBytes { CMBlockBufferReplaceDataBytes(with: $0.baseAddress!, blockBuffer: block, offsetIntoDestination: 0, dataLength: size) }
        CMSampleBufferCreateReady(
            allocator: nil, dataBuffer: block, formatDescription: format, sampleCount: 1, sampleTimingEntryCount: 0,
            sampleTimingArray: nil, sampleSizeEntryCount: 1, sampleSizeArray: &size, sampleBufferOut: &sample
        )
        if let about = sample.flatMap({ CMSampleBufferGetSampleAttachmentsArray($0, createIfNecessary: true) as? [NSMutableDictionary] })?.first {
            about[kCMSampleAttachmentKey_DisplayImmediately] = true
            about[kCMSampleAttachmentKey_NotSync] = !key
        }
        return sample
    }
}

/// The picture, and fingers on it: one clicks and drags where it is, two scroll. Holding still, or a tap
/// with two, is a right click.
private struct Glass: UIViewRepresentable {
    let label: String
    let picture: CGSize
    let send: (Act?) -> Void

    func makeUIView(context: Context) -> Pane {
        let pane = Pane()
        pane.isMultipleTouchEnabled = true
        pane.isAccessibilityElement = true
        pane.accessibilityTraits = .allowsDirectInteraction
        let layer = pane.layer as! AVSampleBufferDisplayLayer
        layer.videoGravity = .resizeAspect
        Player.shared.use(layer.sampleBufferRenderer)
        return pane
    }

    func updateUIView(_ pane: Pane, context: Context) {
        (pane.accessibilityLabel, pane.picture, pane.send) = (label, picture, send)
    }

    static func dismantleUIView(_ pane: Pane, coordinator: ()) { pane.rest() }

    final class Pane: UIView {
        override class var layerClass: AnyClass { AVSampleBufferDisplayLayer.self }

        var picture = CGSize.zero
        var send: (Act?) -> Void = { _ in }

        private enum Doing { case nothing, waiting, dragging, scrolling, done }
        private let slop = 8.0 // a finger is never quite still
        private var doing = Doing.nothing
        private var fingers: [UITouch] = []
        private var start = CGPoint.zero
        private var far = 0.0
        private var left = CGPoint.zero // scrolled less than a point
        private var timer: Timer?

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
            fingers += touches
            if doing == .nothing {
                start = fingers[0].location(in: self)
                (doing, far, left) = (.waiting, 0, .zero)
                go(start)
                timer = .scheduledTimer(withTimeInterval: 0.5, repeats: false) { [weak self] _ in
                    MainActor.assumeIsolated { self?.held() }
                }
            }
            if doing == .waiting, fingers.count > 1 {
                timer?.invalidate()
                doing = fingers.count == 2 ? .scrolling : .done
            }
        }

        override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
            guard let first = fingers.first else { return }
            let at = first.location(in: self)
            if doing == .waiting, hypot(at.x - start.x, at.y - start.y) > slop {
                doing = .dragging
                go(start) // what is under the finger moves, not what it has come to since
                send(.down("Left"))
                timer?.invalidate()
                // The computer lets go of a button when it hears nothing for 3 seconds.
                timer = .scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
                    MainActor.assumeIsolated { self?.send(nil) }
                }
            }
            if doing == .dragging, touches.contains(first) { go(at) }
            if doing == .scrolling { scroll(touches) }
        }

        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
            let first = fingers.first.map(touches.contains) == true
            fingers.removeAll(where: touches.contains)
            switch doing {
            case .waiting: click("Left")
            case .dragging where first: rest()
            case .scrolling where far < slop && fingers.isEmpty: click("Right")
            default: break
            }
            if fingers.isEmpty { rest() }
        }

        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
            fingers.removeAll(where: touches.contains)
            rest()
        }

        /// Lets go of everything. Fingers that are still there do nothing more.
        func rest() {
            timer?.invalidate()
            if doing == .dragging { send(.up("Left")) }
            doing = fingers.isEmpty ? .nothing : .done
        }

        private func held() {
            click("Right")
            doing = .done
        }

        private func click(_ button: String) {
            go(start)
            send(.down(button))
            send(.up(button))
        }

        private func scroll(_ touches: Set<UITouch>) {
            // Their middle moves by the part that each of them has in it.
            for finger in touches where fingers.contains(finger) {
                let (to, from) = (finger.location(in: self), finger.previousLocation(in: self))
                left.x += (to.x - from.x) / Double(fingers.count)
                left.y += (to.y - from.y) / Double(fingers.count)
            }
            far = max(far, hypot(left.x, left.y))
            guard far >= slop else { return }
            // The computer draws two pixels for each of its points.
            let scale = picture.width / 2 / shown.width
            let (x, y) = ((left.x * scale).rounded(.towardZero), (left.y * scale).rounded(.towardZero))
            left.x -= x / scale
            left.y -= y / scale
            if x != 0 || y != 0 { send(.scroll(Int(x), Int(y))) }
        }

        /// The part of this view that has the picture on it.
        private var shown: CGRect { AVMakeRect(aspectRatio: picture, insideRect: bounds) }

        private func go(_ to: CGPoint) {
            let shown = shown
            send(.at(min(max((to.x - shown.minX) / shown.width, 0), 1), min(max((to.y - shown.minY) / shown.height, 0), 1)))
        }
    }
}
