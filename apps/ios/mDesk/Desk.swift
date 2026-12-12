import SwiftUI

struct Device: Identifiable, Equatable {
    let name: String
    let kind: String
    let fingerprint: String
    let addr: String
    let paired: Bool
    /// Milliseconds to it and back. Nil while it is not connected.
    var rtt: Double?
    let outdated: Bool
    var id: String { fingerprint }
    var linked: Bool { rtt != nil }
    /// Phones pair with computers, not with each other.
    var isComputer: Bool { !["android", "iphone", "ipad"].contains(kind) }
}

struct Transfer: Identifiable {
    let id = UUID()
    /// The core's, which starts over when mDesk does.
    let number: Int
    let fingerprint: String
    let name: String
    let incoming: Bool
    var share: Double
    var ended = false
    var error: String?
    /// Where it was saved, when it came in.
    var file: URL?
}

/// What the app knows about the other devices.
@MainActor @Observable
final class Desk {
    static let shared = Desk()

    private(set) var name = UIDevice.current.name
    private(set) var devices: [Device] = []
    private(set) var transfers: [Transfer] = []
    /// Files from another app, waiting for a tap on a computer.
    var shared: [URL] = []
    /// Fingerprint of a computer that was just paired, so that it opens.
    var paired: String?
    var error: String?
    /// The computer whose copied text is ready to paste here.
    private(set) var copied: String?
    /// The user doesn't let mDesk reach the local network.
    var hidden = false
    /// Computers whose system doesn't let mDesk click and type yet.
    private(set) var blocked: Set<String> = []

    /// The computer that this device is an extra screen for.
    var extending: String?
    /// How many pixels its picture has. Nil until there is one.
    var picture: CGSize?
    /// Why there is none.
    var refused: String?

    @ObservationIgnored private var outdated: Set<String> = []
    @ObservationIgnored private var nearby: Nearby?
    @ObservationIgnored private var unblock: Task<Void, Never>?

    var computers: [Device] { devices.filter(\.paired) }

    // MARK: Start and stop

    /// Whether the app wants to be linked. iOS stops every connection of an app that is in the back.
    @ObservationIgnored private var wanted = false
    /// Starts and stops wait for each other.
    @ObservationIgnored private var last: Task<Void, Never>?

    func run(_ on: Bool) {
        guard wanted != on else { return }
        wanted = on
        let before = last
        last = Task {
            await before?.value
            if on { await start() } else { await stop() }
        }
    }

    private func start() async {
        do {
            var dir = URL.applicationSupportDirectory.appending(path: "mDesk")
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            // This device's key is in there: it must not end up on another one.
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try dir.setResourceValues(values)
            // iOS calls every phone "iPhone". The user can change it in the menu.
            try await Core.start(dir: dir, name: UIDevice.current.name, downloads: .documentsDirectory, ipad: !isPhone)
            let service = try await Core.ask("service") as? Core.JSON
            if let port = service?["port"] as? Int32, let txt = service?["txt"] as? [String: String] {
                nearby = Nearby(port: port, txt: txt)
            }
        } catch {
            self.error = "mDesk can't start: \(error.localizedDescription)"
        }
        await refresh()
    }

    private func stop() async {
        nearby?.stop()
        nearby = nil
        await Core.stop()
        // Else the app would come back believing that it is still linked.
        for i in devices.indices { devices[i].rtt = nil }
        for i in transfers.indices where !transfers[i].ended {
            transfers[i].ended = true
            transfers[i].error = "Stopped, because mDesk was closed"
        }
        copies.keys.forEach(sent)
        blocked = []
        picture = nil
    }

    /// Keeps going for as long as iOS allows, which is about half a minute, while files are on their way.
    func leave() {
        let app = UIApplication.shared
        var ticket = UIBackgroundTaskIdentifier.invalid
        let finish = { @MainActor @Sendable [self] in
            guard ticket != .invalid else { return }
            let mine = ticket
            ticket = .invalid
            // The user may be back already.
            if app.applicationState == .background { run(false) }
            Task {
                await last?.value
                app.endBackgroundTask(mine)
            }
        }
        ticket = app.beginBackgroundTask(expirationHandler: finish)
        Task {
            while transfers.contains(where: { !$0.ended }), app.applicationState == .background {
                try? await Task.sleep(for: .milliseconds(300))
            }
            finish()
        }
    }

    // MARK: What the core says

    func refresh() async {
        guard let json = try? await Core.ask("devices") as? Core.JSON else { return }
        name = json["name"] as? String ?? name
        let new = list(json["peers"], paired: true) + list(json["nearby"], paired: false)
        if new != devices { devices = new }
        // Files stop when the screen goes dark, and so does a screen.
        UIApplication.shared.isIdleTimerDisabled = extending != nil || transfers.contains { !$0.ended }
    }

    private func list(_ json: Any?, paired: Bool) -> [Device] {
        (json as? [Core.JSON] ?? []).compactMap { d in
            guard let name = d["name"] as? String, let kind = d["kind"] as? String,
                  let fingerprint = d["fingerprint"] as? String, let addr = d["addr"] as? String else { return nil }
            return Device(
                name: name, kind: kind, fingerprint: fingerprint, addr: addr, paired: paired, rtt: d["rtt"] as? Double,
                outdated: d["outdated"] as? Bool == true || outdated.contains(fingerprint)
            )
        }
    }

    func on(_ e: Core.JSON) {
        let fingerprint = e["fingerprint"] as? String ?? ""
        switch e["type"] as? String {
        case "progress": return progress(e)
        case "ended": return ended(e)
        case "text":
            guard let from = computers.first(where: { $0.fingerprint == fingerprint }), takesCopies(from) else { return }
            UIPasteboard.general.string = e["text"] as? String
            copied = from.name
            return
        case "blocked": return blocked(fingerprint)
        case "noScreen":
            if fingerprint == extending { refused = e["why"] as? String }
            return
        case "outdated": outdated.insert(fingerprint)
        case "connected": outdated.remove(fingerprint)
        case "unpaired":
            UserDefaults.standard.removeObject(forKey: "clipboard:\(fingerprint)")
            if fingerprint == extending { extending = nil }
        case "paired": paired = fingerprint
        default: break
        }
        Task { await refresh() }
    }

    /// The computer says it again while fingers move, so silence means that it works now.
    private func blocked(_ fingerprint: String) {
        blocked.insert(fingerprint)
        unblock?.cancel()
        unblock = Task {
            try? await Task.sleep(for: .seconds(8))
            if !Task.isCancelled { blocked = [] }
        }
    }

    // MARK: Pairing and copies

    func pair(_ addr: String, _ code: String) async throws {
        try await Core.ask("pair", ["addr": addr, "code": code])
        await refresh()
    }

    func unpair(_ device: Device) async {
        do { try await Core.ask("unpair", ["fingerprint": device.fingerprint]) } catch { self.error = error.localizedDescription }
        await refresh()
    }

    /// On until the user switches it off for a computer.
    func takesCopies(_ device: Device) -> Bool {
        UserDefaults.standard.object(forKey: "clipboard:\(device.fingerprint)") as? Bool ?? true
    }

    func takeCopies(_ device: Device, _ on: Bool) {
        UserDefaults.standard.set(on, forKey: "clipboard:\(device.fingerprint)")
    }

    func send(_ device: Device, text: String) async throws {
        copied = nil
        try await Core.ask("sendText", ["fingerprint": device.fingerprint, "text": text])
    }

    /// Copied on the computer while mDesk was closed here.
    func wantText(_ device: Device) async throws {
        copied = nil
        try await Core.ask("wantText", ["fingerprint": device.fingerprint])
    }

    /// Asks a computer for an extra screen of this many pixels, and for what it plays. Again for a whole picture,
    /// nil to stop.
    func extend(_ device: Device, _ size: CGSize?, sound: Bool = false) async {
        let size = size ?? .zero
        let rate = ProcessInfo.processInfo.isLowPowerModeEnabled ? 60 : UIScreen.main.maximumFramesPerSecond
        do {
            try await Core.ask("extend", [
                "fingerprint": device.fingerprint, "width": size.width, "height": size.height, "rate": rate, "sound": sound,
            ])
        } catch {} // Not connected: it has none by now, and gets asked again.
    }

    /// What other devices call this one.
    func rename(_ name: String) async throws {
        try await Core.ask("rename", ["text": name])
        let service = try await Core.ask("service") as? Core.JSON
        if let txt = service?["txt"] as? [String: String] { nearby?.say(txt) }
        await refresh()
    }

    // MARK: Files

    nonisolated static let outgoing = URL.temporaryDirectory.appending(path: "outgoing")
    /// The copies that are still being sent, by transfer.
    @ObservationIgnored private var copies: [Int: URL] = [:]

    /// A copy in a folder of its own. It takes no space: both share it until one of them changes.
    nonisolated static func copy(_ file: URL) throws -> URL {
        let open = file.startAccessingSecurityScopedResource()
        defer { if open { file.stopAccessingSecurityScopedResource() } }
        let folder = outgoing.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let copy = folder.appending(path: file.lastPathComponent)
        var failed: NSError?, result: Result<Void, Error> = .success(())
        // Waits for a file that is still in iCloud.
        NSFileCoordinator().coordinate(readingItemAt: file, options: .withoutChanges, error: &failed) { url in
            result = Result { try FileManager.default.copyItem(at: url, to: copy) }
        }
        if let failed { throw failed }
        try result.get()
        return copy
    }

    /// Sends copies, and deletes each of them when it is through.
    func send(_ device: Device, copies files: [URL]) async throws {
        let answer = try await Core.ask("sendFiles", ["fingerprint": device.fingerprint, "paths": files.map(\.path)]) as? Core.JSON
        for (number, file) in zip(answer?["ids"] as? [Int] ?? [], files) { copies[number] = file }
        // Small ones may be through already.
        transfers.filter(\.ended).forEach { sent($0.number) }
    }

    func send(_ device: Device, files: [URL]) async throws {
        let copies = try await Task.detached { try files.map(Self.copy) }.value
        try await send(device, copies: copies)
    }

    private func sent(_ number: Int) {
        guard let copy = copies.removeValue(forKey: number) else { return }
        try? FileManager.default.removeItem(at: copy.deletingLastPathComponent())
    }

    private func progress(_ e: Core.JSON) {
        guard let number = e["id"] as? Int, let done = e["done"] as? Double, let total = e["total"] as? Double else { return }
        let share = total == 0 ? 0 : done / total
        if let i = transfers.firstIndex(where: { $0.number == number && !$0.ended }) { return transfers[i].share = share }
        transfers.insert(
            Transfer(
                number: number, fingerprint: e["fingerprint"] as? String ?? "", name: e["name"] as? String ?? "",
                incoming: e["incoming"] as? Bool == true, share: share
            ),
            at: 0
        )
    }

    private func ended(_ e: Core.JSON) {
        guard let number = e["id"] as? Int else { return }
        if let i = transfers.firstIndex(where: { $0.number == number && !$0.ended }) {
            transfers[i].ended = true
            transfers[i].share = 1
            transfers[i].error = e["error"] as? String
            if transfers[i].incoming { transfers[i].file = (e["path"] as? String).map { URL(filePath: $0) } }
        }
        sent(number)
    }

    func clear(_ device: Device) {
        let mine = transfers.filter { $0.fingerprint == device.fingerprint }
        Task { for t in mine where !t.ended { _ = try? await Core.ask("cancel", ["id": t.number]) } }
        transfers.removeAll { $0.fingerprint == device.fingerprint && $0.ended }
    }

    // MARK: Trackpad

    @ObservationIgnored private var acts: [Act] = []
    @ObservationIgnored private var sending = false

    /// Passes on what fingers do on the trackpad. One message at a time keeps the order, and what
    /// happens meanwhile goes together in the next. Nil only says that fingers are still down.
    func act(_ device: Device, _ act: Act?) {
        if let act { Act.add(act, to: &acts) }
        if sending { return }
        sending = true
        Task {
            repeat {
                let batch = acts.map(\.json)
                acts = []
                // Late clicks would land anywhere, so what can't be sent is dropped.
                do { try await Core.ask("acts", ["fingerprint": device.fingerprint, "acts": batch]) } catch { acts = [] }
            } while !acts.isEmpty
            sending = false
        }
    }
}
