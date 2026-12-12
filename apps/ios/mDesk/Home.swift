import PhotosUI
import QuickLook
import SwiftUI

private enum Tab: String, CaseIterable {
    case desk = "Desk", pad = "Trackpad", files = "Files"
}

struct Home: View {
    @State private var tab = Tab.desk
    @State private var chosen: String? // which computer, when there are several
    @State private var pairing = false
    @State private var typing = false // the keyboard needs the room
    @State private var menu = false
    private var desk: Desk { .shared }

    var body: some View {
        let computers = desk.computers
        let device = computers.first { $0.fingerprint == chosen } ?? computers.first(where: \.linked) ?? computers.first
        GeometryReader { space in
            let wide = space.size.width >= 720
            VStack(spacing: 0) {
                Header(device: device, computers: computers, menu: { menu = true }) { chosen = $0 }
                Divide()
                Group {
                    if !desk.shared.isEmpty {
                        Give(computers: computers, give: give)
                    } else if let device, !pairing {
                        if wide {
                            HStack(spacing: 0) {
                                Page { Overview(device: device, open: { tab = $0 }) { pairing = true } }.frame(width: 400)
                                Color.line.frame(width: 1)
                                if tab == .files { Page { Files(device: device) } } else { Pad(device: device) }
                            }
                        } else {
                            switch tab {
                            case .desk: Page { Overview(device: device, open: { tab = $0 }) { pairing = true } }
                            case .pad: Pad(device: device)
                            case .files: Page { Files(device: device) }
                            }
                        }
                    } else {
                        Page { Pairing(back: device == nil ? nil : { pairing = false }) }
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                // Another computer starts from scratch.
                .id(device?.fingerprint)
                if device != nil, desk.shared.isEmpty, !pairing, !typing {
                    // The desk is always in view when there is room.
                    Tabs(tabs: wide ? [.pad, .files] : Tab.allCases, now: wide && tab == .desk ? .pad : tab) { tab = $0 }
                }
            }
        }
        .accessibilityHidden(menu)
        .overlay(alignment: .leading) {
            ZStack(alignment: .leading) {
                if menu {
                    Color.black.opacity(0.5).ignoresSafeArea().onTapGesture { menu = false }.accessibilityHidden(true)
                    SideMenu { menu = false }.transition(.move(edge: .leading))
                }
            }
            .animation(.easeOut(duration: 0.2), value: menu)
        }
        .foregroundStyle(Color.ink).tint(.signal).background(Color.bg)
        .fullScreenCover(isPresented: Binding { desk.extending != nil } set: { if !$0 { desk.extending = nil } }) {
            if let device = computers.first(where: { $0.fingerprint == desk.extending }) { ExtraScreen(device: device) }
        }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in typing = true }
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in typing = false }
        .onChange(of: desk.paired) {
            guard let paired = desk.paired else { return }
            (chosen, pairing, tab) = (paired, false, .desk)
            desk.paired = nil
        }
        // With one computer there is nothing to choose.
        .onChange(of: [desk.shared.isEmpty, computers.first?.linked == true], initial: true) {
            if !desk.shared.isEmpty, computers.count == 1, computers[0].linked { give(computers[0]) }
        }
    }

    private func give(_ device: Device) {
        let files = desk.shared
        desk.shared = []
        (chosen, pairing, tab) = (device.fingerprint, false, .files)
        Task {
            do { try await desk.send(device, copies: files) } catch { desk.error = "Not sent: \(error.localizedDescription)" }
        }
    }
}

struct Page<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) { content }
                .padding(.horizontal, 16).padding(.vertical, 20).frame(maxWidth: 560).frame(maxWidth: .infinity)
        }
        .scrollDismissesKeyboard(.interactively)
    }
}

private func ms(_ rtt: Double) -> String { rtt < 1 ? "<1 ms" : "\(Int(rtt.rounded())) ms" }

/// Which computer this is about, and how the link to it is.
private struct Header: View {
    let device: Device?
    let computers: [Device]
    let menu: () -> Void
    let choose: (String) -> Void

    var body: some View {
        HStack(spacing: 12) {
            Button(action: menu) { Image("Logo").resizable().frame(width: 32, height: 32).frame(width: 44, height: 44).contentShape(.rect) }
                .buttonStyle(.plain).accessibilityLabel("Menu").padding(.horizontal, -6)
            VStack(alignment: .leading, spacing: 2) {
                Text(device?.name ?? "mDesk").font(.headline).lineLimit(1)
                if let device {
                    HStack(spacing: 6) {
                        Circle().fill(device.linked ? Color.ok : .muted).frame(width: 8, height: 8)
                        Readout(device.outdated ? "Other version of mDesk" : device.rtt.map { "Linked · \(ms($0))" } ?? "Not connected")
                    }
                }
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: 0)
            if computers.count > 1 {
                Menu {
                    ForEach(computers) { computer in
                        Button(computer.name) { choose(computer.fingerprint) }
                    }
                } label: {
                    Readout("Switch", color: .ink).padding(.horizontal, 12).frame(minHeight: 44).overlay(shape.strokeBorder(Color.line))
                }
                .accessibilityLabel("Switch to another computer")
            }
        }
        .padding(.horizontal, 16).padding(.vertical, 12)
    }
}

private struct Tabs: View {
    let tabs: [Tab]
    let now: Tab
    let choose: (Tab) -> Void

    var body: some View {
        HStack(spacing: 0) {
            ForEach(tabs, id: \.self) { tab in
                let on = tab == now
                Button { choose(tab) } label: {
                    VStack(spacing: 4) {
                        Image(tab.rawValue).renderingMode(.template).foregroundStyle(on ? Color.signal : .muted)
                        Text(tab.rawValue).font(.footnote.weight(on ? .semibold : .regular)).foregroundStyle(on ? Color.ink : .muted)
                    }
                    .padding(.top, 10).padding(.bottom, 6).frame(maxWidth: .infinity)
                    .overlay(alignment: .top) { if on { Color.signal.frame(height: 2) } }.contentShape(.rect)
                }
                .buttonStyle(.plain).accessibilityAddTraits(on ? .isSelected : [])
            }
        }
        .background(alignment: .top) { Divide() }
        .background(Color.panel, ignoresSafeAreaEdges: .bottom)
    }
}

/// What goes both ways between this device and a computer.
private struct Overview: View {
    let device: Device
    let open: (Tab) -> Void
    let pair: () -> Void
    @State private var takesCopies: Bool
    @State private var unpairing = false

    init(device: Device, open: @escaping (Tab) -> Void, pair: @escaping () -> Void) {
        (self.device, self.open, self.pair) = (device, open, pair)
        _takesCopies = State(initialValue: Desk.shared.takesCopies(device))
    }

    var body: some View {
        let here = Desk.shared.name
        Problems()
        if device.outdated {
            Note("\(device.name) runs another version of mDesk. Install the newest one on both.")
        } else if !device.linked {
            Note("Open mDesk on \(device.name), in the same network as this \(here).")
        }
        Flow(from: here, to: device.name) {
            Copied(device: device)
            Divide()
            link("Photos and files", "In other apps, Share then mDesk sends one at a time") { open(.files) }
            Divide()
            link("Trackpad and keyboard", "Move the pointer and type from here") { open(.pad) }
        }
        Flow(from: device.name, to: here) {
            // shortcut: Windows and Linux can't add a screen yet: Task 33.
            if device.kind == "mac" {
                link("Extra screen", "Drag windows over from \(device.name), and touch them here") { Desk.shared.extending = device.fingerprint }
                    .disabled(!device.linked)
                Divide()
            }
            Line(name: "Copied text", detail: "Ready to paste here by itself while mDesk is open") {
                Toggle("Copied text from \(device.name)", isOn: $takesCopies).labelsHidden().toggleStyle(Segmented())
            }
            Divide()
            Line(name: "Files", detail: "They stay in the Files app, in the mDesk folder") {}
        }
        .onChange(of: takesCopies) { Desk.shared.takeCopies(device, takesCopies) }
        Small("iOS pauses mDesk when you leave it. Open it again and it links by itself.")
        Button("Pair another computer", action: pair).buttonStyle(.plainer)
        Button(unpairing ? "Tap again to unpair" : "Unpair \(device.name)") {
            if unpairing { Task { await Desk.shared.unpair(device) } } else { unpairing = true }
        }
        .buttonStyle(.danger)
    }

    private func link(_ name: String, _ detail: String, _ go: @escaping () -> Void) -> some View {
        Button(action: go) {
            Line(name: name, detail: detail) { Readout("Open", color: .signal).accessibilityHidden(true) }.contentShape(.rect)
        }
        .buttonStyle(.plain)
    }
}

/// Text copied here goes to the computer. With the system's own button, iOS doesn't ask every time.
private struct Copied: View {
    let device: Device

    var body: some View {
        Line(name: "Copied text", detail: "Tap Paste to send it to \(device.name)") {
            PasteButton(payloadType: String.self) { texts in
                guard let text = texts.first else { return }
                Task { @MainActor in
                    do { try await Desk.shared.send(device, text: text) } catch { Desk.shared.error = "Not sent: \(error.localizedDescription)" }
                }
            }
            .buttonBorderShape(.roundedRectangle(radius: 10)).disabled(!device.linked)
        }
    }
}

private struct Problems: View {
    @Environment(\.openURL) private var openURL

    var body: some View {
        if let error = Desk.shared.error {
            Note(error)
            Button("OK") { Desk.shared.error = nil }.buttonStyle(.quiet)
        }
        if Desk.shared.hidden {
            Note("Allow mDesk to reach your local network, or it can't find your computers.")
            Button("Open settings") { openURL(URL(string: UIApplication.openSettingsURLString)!) }.buttonStyle(.plainer)
        }
    }
}

/// Scanning comes first. Typing the code is for when that doesn't work.
private struct Pairing: View {
    let back: (() -> Void)?
    @State private var typing = false
    @State private var to: String?

    var body: some View {
        let nearby = Desk.shared.devices.filter { !$0.paired && $0.isComputer }
        if let back { Button("← Back", action: back).buttonStyle(.quiet).fixedSize() }
        Text(typing ? "Type the code" : "Scan to pair").font(.largeTitle.bold()).accessibilityAddTraits(.isHeader)
        Problems()
        if typing {
            let device = nearby.first { $0.fingerprint == to }
            ForEach(nearby) { d in
                Button { to = d == device ? nil : d.fingerprint } label: {
                    Tile(device: d, detail: d.outdated ? "Other version of mDesk" : "Nearby", selected: d == device)
                }
                .buttonStyle(.plain)
            }
            Typed(device: device)
        } else {
            Scan()
        }
        Button(typing ? "Scan instead" : "Type the code instead") { typing.toggle() }.buttonStyle(.plainer)
        Small("This device and the computer have to be in the same network. A hotspot works too.")
    }
}

private struct Typed: View {
    let device: Device?
    @State private var addr = ""
    @State private var code = ""
    @State private var error: String?
    @State private var busy = false

    var body: some View {
        if device == nil {
            Field(label: "Address, shown under This device", hint: "192.168.1.20", value: $addr).keyboardType(.numbersAndPunctuation)
        }
        Field(label: "Code on \(device?.name ?? "the computer")", hint: "482 915", value: $code).keyboardType(.numberPad)
        if let error { Note(error) }
        Button(busy ? "Pairing…" : "Pair") {
            busy = true
            error = nil
            Task {
                // Success opens the computer.
                do { try await Desk.shared.pair(device?.addr ?? addr, code) } catch { self.error = error.localizedDescription.capitalizedFirst }
                busy = false
            }
        }
        .buttonStyle(.primary)
        .disabled(busy || code.filter(\.isNumber).count != 6 || (device == nil && addr.trimmingCharacters(in: .whitespaces).isEmpty))
    }
}

/// Files from another app's share sheet, when there are several computers or none is linked.
private struct Give: View {
    let computers: [Device]
    let give: (Device) -> Void

    var body: some View {
        let count = Desk.shared.shared.count
        Page {
            Text("Send \(count == 1 ? "1 file" : "\(count) files") to").font(.largeTitle.bold()).accessibilityAddTraits(.isHeader)
            ForEach(computers) { d in
                Button { give(d) } label: { Tile(device: d, detail: d.rtt.map(ms) ?? "Not connected") }.buttonStyle(.plain).disabled(!d.linked)
            }
            if computers.isEmpty { Note("Pair a computer first, then share it again.") }
            Button("Don't send") {
                Desk.shared.shared.forEach { try? FileManager.default.removeItem(at: $0.deletingLastPathComponent()) }
                Desk.shared.shared = []
            }
            .buttonStyle(.quiet)
        }
    }
}

/// A photo or video from the library, as a file of our own.
private struct Picked: Transferable {
    let file: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(importedContentType: .movie) { Picked(file: try Desk.copy($0.file)) }
        FileRepresentation(importedContentType: .image) { Picked(file: try Desk.copy($0.file)) }
    }
}

private struct Files: View {
    let device: Device
    @State private var photos: [PhotosPickerItem] = []
    @State private var picking = false
    @State private var preparing = false
    @State private var error: String?
    @State private var opened: URL?

    var body: some View {
        let mine = Desk.shared.transfers.filter { $0.fingerprint == device.fingerprint }
        Problems()
        // Only Apple's devices open its own photo format everywhere.
        PhotosPicker(selection: $photos, preferredItemEncoding: device.kind == "mac" ? .current : .compatible) {
            Text(preparing ? "Getting them ready…" : "Send photos")
        }
        .buttonStyle(.primary).disabled(!device.linked || preparing)
        .onChange(of: photos) {
            guard !photos.isEmpty else { return }
            let chosen = photos
            photos = []
            run {
                var files: [URL] = []
                for photo in chosen {
                    if let file = try await photo.loadTransferable(type: Picked.self)?.file { files.append(file) }
                }
                if files.count < chosen.count { error = "Some of them can't be read." }
                try await Desk.shared.send(device, copies: files)
            }
        }
        Button("Send files") { picking = true }.buttonStyle(.plainer).disabled(!device.linked || preparing)
            .fileImporter(isPresented: $picking, allowedContentTypes: [.item], allowsMultipleSelection: true) { picked in
                run { try await Desk.shared.send(device, files: picked.get()) }
            }
        Button("Get what \(device.name) copied") { run { try await Desk.shared.wantText(device) } }
            .buttonStyle(.plainer).disabled(!device.linked || !Desk.shared.takesCopies(device))
        if let from = Desk.shared.copied { Readout("Copied on \(from). Ready to paste.") }
        Flow(from: Desk.shared.name, to: device.name) { Copied(device: device) }
        if let error { Note(error) }
        if mine.isEmpty { Small("Files from \(device.name) show up here, and stay in the Files app, in the mDesk folder.") }
        ForEach(mine.prefix(20)) { row($0) }
            .quickLookPreview($opened)
        if !mine.isEmpty {
            Button(mine.contains { !$0.ended } ? "Cancel" : "Clear") { Desk.shared.clear(device) }.buttonStyle(.quiet)
        }
    }

    /// Goes on when this tab closes.
    private func run(_ work: @escaping @MainActor () async throws -> Void) {
        error = nil
        preparing = true
        Task { @MainActor in
            do { try await work() } catch { self.error = error.localizedDescription.capitalizedFirst }
            preparing = false
        }
    }

    private func row(_ t: Transfer) -> some View {
        Button { opened = t.file } label: {
            VStack(alignment: .leading, spacing: 6) {
                Text(t.name).lineLimit(1).truncationMode(.middle)
                Readout(t.error ?? (t.ended ? (t.incoming ? "Saved · tap to open" : "Sent") : "\(t.incoming ? "Receiving" : "Sending") · \(Int(t.share * 100))%"))
                if !t.ended { ProgressView(value: t.share).tint(.signal) }
            }
            .padding(14).frame(maxWidth: .infinity, alignment: .leading)
            .background(Color.panel, in: shape).overlay(shape.strokeBorder(Color.line)).contentShape(shape)
        }
        // Not disabled, which would fade it.
        .buttonStyle(.plain).allowsHitTesting(t.file != nil).accessibilityRemoveTraits(t.file == nil ? .isButton : [])
    }
}
