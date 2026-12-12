import SwiftUI

@main
struct MDeskApp: App {
    @UIApplicationDelegateAdaptor private var turning: Turning
    @Environment(\.scenePhase) private var phase

    init() {
        try? FileManager.default.removeItem(at: Desk.outgoing) // copies that were left behind
        #if DEBUG
        checks()
        #endif
    }

    var body: some Scene {
        WindowGroup {
            Home()
                // "Open in mDesk" in another app's share sheet.
                .onOpenURL { url in
                    do { Desk.shared.shared.append(try Desk.copy(url)) } catch { Desk.shared.error = error.localizedDescription }
                }
                .task(id: phase) {
                    // How good the link is, and devices that come and go.
                    while phase == .active, !Task.isCancelled {
                        await Desk.shared.refresh()
                        try? await Task.sleep(for: .seconds(2))
                    }
                }
        }
        .onChange(of: phase, initial: true) {
            switch phase {
            case .active: Desk.shared.run(true)
            case .background: Desk.shared.leave()
            default: break
            }
        }
    }
}

#if DEBUG
private func checks() {
    assert(pairingCode("https://192.168.1.20:47123/#482915")! == ("192.168.1.20:47123", "482915"))
    for other in ["https://192.168.1.20/", "http://192.168.1.20/#482915", "https://example.com/#48291x", "WIFI:S:x;;"] {
        assert(pairingCode(other) == nil)
    }
    var acts: [Act] = []
    for act in [Act.move(1, 2), .move(3, -1), .down("Left"), .move(1, 1), .scroll(0, 2), .scroll(1, 2), .text("a"), .text("b")] {
        Act.add(act, to: &acts)
    }
    acts += [.at(0, 0)]
    Act.add(.at(0.5, 1), to: &acts)
    assert(acts == [.move(4, 1), .down("Left"), .move(1, 1), .scroll(1, 4), .text("ab"), .at(0.5, 1)])
    let video: [UInt8] = [0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68, 2, 0, 0, 1, 0x65, 0, 0, 3, 1]
    assert(video.withUnsafeBufferPointer { Player.units($0).map(Array.init) } == [[0x67, 1], [0x68, 2], [0x65, 0, 0, 3, 1]])
}
#endif
