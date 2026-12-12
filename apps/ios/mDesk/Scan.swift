import AVFoundation
import SwiftUI

/// Address and code from "https://192.168.1.20:47123/#482915".
func pairingCode(_ text: String) -> (addr: String, code: String)? {
    guard let url = URLComponents(string: text), url.scheme == "https", let host = url.host, !host.isEmpty,
          let code = url.fragment, code.count == 6, code.allSatisfy({ $0.isASCII && $0.isNumber }) else { return nil }
    return (url.port.map { "\(host):\($0)" } ?? host, code)
}

/// Pairs with the computer whose code the camera sees. Success opens it, so this needs no answer.
struct Scan: View {
    @Environment(\.openURL) private var openURL
    @State private var allowed = AVCaptureDevice.authorizationStatus(for: .video)
    @State private var busy = false
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            if allowed == .authorized, let camera = AVCaptureDevice.default(for: .video) {
                Finder(camera: camera, found: found)
                    .aspectRatio(1, contentMode: .fit).clipShape(shape).overlay(shape.strokeBorder(Color.line))
                    .accessibilityElement().accessibilityLabel("Camera")
                Readout(busy ? "Pairing…" : "Point the camera at the code")
            } else if allowed == .authorized {
                Note("This device has no camera. Type the code instead.")
            } else if allowed == .denied || allowed == .restricted {
                Note("mDesk needs the camera to scan the code. You can also type the code below.")
                Button("Allow the camera") { openURL(URL(string: UIApplication.openSettingsURLString)!) }.buttonStyle(.primary)
            }
            if let error { Note(error) }
            Small("On your Mac or PC, open mDesk and click Pair a device. The code shows up there.")
        }
        .task {
            if allowed == .notDetermined {
                _ = await AVCaptureDevice.requestAccess(for: .video)
                allowed = AVCaptureDevice.authorizationStatus(for: .video)
            }
        }
    }

    private func found(_ text: String) {
        if busy { return }
        guard let (addr, code) = pairingCode(text) else { return error = "That is not a code from mDesk." }
        busy = true
        error = nil
        Task {
            do { try await Desk.shared.pair(addr, code) } catch {
                self.error = "\(error.localizedDescription.capitalizedFirst) Show a new code, then scan again."
            }
            busy = false
        }
    }
}

extension String {
    var capitalizedFirst: String {
        let text = prefix(1).uppercased() + dropFirst()
        return text.hasSuffix(".") || text.hasSuffix("?") ? text : text + "."
    }
}

/// The camera's picture. iOS finds the QR codes in it.
private struct Finder: UIViewRepresentable {
    let camera: AVCaptureDevice
    let found: (String) -> Void

    func makeUIView(context: Context) -> Preview { Preview(camera) }

    func updateUIView(_ view: Preview, context: Context) { view.found = found }

    static func dismantleUIView(_ view: Preview, coordinator: ()) { view.stop() }

    final class Preview: UIView, AVCaptureMetadataOutputObjectsDelegate {
        var found: ((String) -> Void)?
        private let session = AVCaptureSession()
        private let queue = DispatchQueue(label: "camera")
        private let turn: AVCaptureDevice.RotationCoordinator
        private var turning: NSKeyValueObservation?

        override class var layerClass: AnyClass { AVCaptureVideoPreviewLayer.self }

        init(_ camera: AVCaptureDevice) {
            turn = AVCaptureDevice.RotationCoordinator(device: camera, previewLayer: nil)
            super.init(frame: .zero)
            let preview = layer as! AVCaptureVideoPreviewLayer
            preview.session = session
            preview.videoGravity = .resizeAspectFill
            let output = AVCaptureMetadataOutput()
            guard let input = try? AVCaptureDeviceInput(device: camera), session.canAddInput(input), session.canAddOutput(output) else { return }
            session.addInput(input)
            session.addOutput(output)
            output.setMetadataObjectsDelegate(self, queue: .main)
            output.metadataObjectTypes = [.qr]
            turning = turn.observe(\.videoRotationAngleForHorizonLevelPreview, options: [.initial, .new]) { [weak preview] turn, _ in
                let angle = turn.videoRotationAngleForHorizonLevelPreview
                DispatchQueue.main.async {
                    if let link = preview?.connection, link.isVideoRotationAngleSupported(angle) { link.videoRotationAngle = angle }
                }
            }
            queue.async { [session] in session.startRunning() }
        }

        required init?(coder: NSCoder) { nil }

        func stop() {
            queue.async { [session] in session.stopRunning() }
        }

        func metadataOutput(_ output: AVCaptureMetadataOutput, didOutput objects: [AVMetadataObject], from connection: AVCaptureConnection) {
            if let text = (objects.first as? AVMetadataMachineReadableCodeObject)?.stringValue { found?(text) }
        }
    }
}
