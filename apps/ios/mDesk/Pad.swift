import SwiftUI

/// What a finger did, in the core's words.
enum Act: Equatable {
    case move(Double, Double), scroll(Int, Int), down(String), up(String), keys([Int]), combo([Int], String), text(String)
    /// A place on the computer's extra screen, as shares of its width and height.
    case at(Double, Double)

    var json: [String: Any] {
        switch self {
        case .move(let x, let y): ["move": [x, y]]
        case .scroll(let x, let y): ["scroll": [x, y]]
        case .down(let button): ["down": button]
        case .up(let button): ["up": button]
        case .keys(let codes): ["keys": codes]
        case .combo(let codes, let letter): ["combo": [codes, letter] as [Any]]
        case .text(let text): ["text": text]
        case .at(let x, let y): ["at": [x, y]]
        }
    }

    /// Moves, scrolls and text that wait one after the other go as one.
    static func add(_ act: Act, to acts: inout [Act]) {
        switch (acts.last, act) {
        case (.move(let x, let y), .move(let dx, let dy)): acts[acts.count - 1] = .move(x + dx, y + dy)
        case (.scroll(let x, let y), .scroll(let dx, let dy)): acts[acts.count - 1] = .scroll(x + dx, y + dy)
        case (.text(let a), .text(let b)): acts[acts.count - 1] = .text(a + b)
        case (.at, .at): acts[acts.count - 1] = act
        default: acts.append(act)
        }
    }
}

let ctrl = 29, alt = 56, meta = 125, backspace = 14, enter = 28

/// This device as a trackpad and keyboard for a computer.
struct Pad: View {
    let device: Device
    @State private var down: Set<String> = [] // mouse buttons
    @State private var touched = false
    @State private var typing = false
    @State private var typed = "" // only to see it here
    @State private var held: Set<Int> = [] // Ctrl and such, for the next key

    var body: some View {
        VStack(spacing: 8) {
            ZStack(alignment: .bottom) {
                Dots()
                Surface(touched: { touched = $0 }, press: press, send: send)
                hint.padding(16).allowsHitTesting(false)
            }
            .background(Color.panel).clipShape(large).overlay(large.strokeBorder(touched ? Color.signal : .line))
            HStack(spacing: 8) {
                button("Left")
                button("Right")
            }
            let mac = device.kind == "mac"
            row([("Esc", 1), ("Tab", 15), ("Ctrl", ctrl), (mac ? "Opt" : "Alt", alt), (mac ? "Cmd" : "Win", meta)])
            row([("Del", 111), ("←", 105), ("↓", 108), ("↑", 103), ("→", 106)])
            field
        }
        .padding(12)
        // The computer lets go of a button when it hears nothing for 3 seconds.
        .task(id: down) {
            while !down.isEmpty, !Task.isCancelled {
                try? await Task.sleep(for: .seconds(1))
                if !Task.isCancelled { send(nil) }
            }
        }
    }

    @ViewBuilder private var hint: some View {
        if !device.linked {
            Note("\(device.name) is not connected.")
        } else if Desk.shared.blocked.contains(device.fingerprint) {
            Note("\(device.name) has to allow this first. On it, open mDesk, click this device, then Open System Settings.")
        } else if !typing {
            Readout("Tap to click · 2 fingers scroll\n2-finger tap: right click\nTap, then hold: drag").multilineTextAlignment(.center)
        }
    }

    private func send(_ act: Act?) { Desk.shared.act(device, act) }

    private func press(_ button: String, _ on: Bool) {
        guard on != down.contains(button) else { return }
        if on { down.insert(button) } else { down.remove(button) }
        send(on ? .down(button) : .up(button))
    }

    private func key(_ code: Int) {
        send(.keys(held.sorted() + [code]))
        held = []
    }

    private func button(_ name: String) -> some View {
        Text(name).frame(maxWidth: .infinity, minHeight: 52)
            .background(down.contains(name) ? Color.raise : .panel, in: shape).overlay(shape.strokeBorder(Color.line))
            .contentShape(shape)
            .gesture(DragGesture(minimumDistance: 0).onChanged { _ in press(name, true) }.onEnded { _ in press(name, false) })
            // A gesture that the system takes away has no end.
            .onDisappear { press(name, false) }
            .accessibilityLabel("\(name) mouse button").accessibilityAddTraits(.isButton)
            // From VoiceOver there is only a click.
            .accessibilityAction {
                press(name, true)
                press(name, false)
            }
    }

    private func row(_ keys: [(name: String, code: Int)]) -> some View {
        HStack(spacing: 6) {
            ForEach(keys, id: \.code) { name, code in
                let sticky = [ctrl, alt, meta].contains(code), on = held.contains(code)
                let says = ["←": "Left arrow", "↓": "Down arrow", "↑": "Up arrow", "→": "Right arrow", "Del": "Delete", "Esc": "Escape"]
                Button {
                    if !sticky { key(code) } else if on { held.remove(code) } else { held.insert(code) }
                } label: {
                    Readout(name, color: .ink).frame(maxWidth: .infinity, minHeight: 48).background(Color.panel, in: shape)
                        .overlay(shape.strokeBorder(on ? Color.signal : .line, lineWidth: on ? 2 : 1)).contentShape(shape)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(says[name] ?? name).accessibilityAddTraits(on ? .isSelected : [])
            }
        }
    }

    private var field: some View {
        HStack(spacing: 8) {
            ZStack(alignment: .leading) {
                Text(typed.isEmpty ? "Type on \(device.name)" : typed).foregroundStyle(typed.isEmpty ? Color.muted : .ink)
                    .lineLimit(1).truncationMode(.head).padding(.horizontal, 16).accessibilityHidden(true)
                Keyboard(on: $typing, label: "Type on \(device.name)", text: type, backspace: {
                    key(backspace)
                    typed = String(typed.dropLast())
                })
            }
            .frame(height: 52).background(Color.bg, in: shape)
            .overlay(shape.strokeBorder(typing ? Color.signal : .line))
            if typing {
                Button("Done") { typing = false }.buttonStyle(.quiet).frame(width: 90)
            }
        }
        .onChange(of: typing) { typed = "" }
    }

    private func type(_ text: String) {
        if text == "\n" {
            key(enter)
            typed = ""
        } else if held.isEmpty {
            send(.text(text))
            typed = String((typed + text).suffix(80))
        } else {
            // A shortcut types nothing.
            for letter in text.lowercased() { send(.combo(held.sorted(), String(letter))) }
            held = []
        }
    }
}

/// Opens the screen keyboard and passes on every key, without keeping any text.
struct Keyboard: UIViewRepresentable {
    @Binding var on: Bool
    let label: String
    let text: (String) -> Void
    let backspace: () -> Void

    func makeUIView(context: Context) -> Keys {
        let keys = Keys()
        keys.isAccessibilityElement = true
        keys.accessibilityTraits = .button
        keys.addGestureRecognizer(UITapGestureRecognizer(target: keys, action: #selector(Keys.tapped)))
        return keys
    }

    func updateUIView(_ keys: Keys, context: Context) {
        (keys.changed, keys.text, keys.backspace, keys.accessibilityLabel) = ({ on = $0 }, text, backspace, label)
        if on != keys.isFirstResponder {
            DispatchQueue.main.async { _ = on ? keys.becomeFirstResponder() : keys.resignFirstResponder() }
        }
    }

    // shortcut: no UITextInput, so keyboards that compose letters (Chinese, Japanese) may not work; add it when someone types in them.
    final class Keys: UIView, UIKeyInput {
        var changed: (Bool) -> Void = { _ in }
        var text: (String) -> Void = { _ in }
        var backspace: () -> Void = {}

        // What is typed belongs to the computer, so nothing here may change or remember it.
        var autocorrectionType = UITextAutocorrectionType.no
        var autocapitalizationType = UITextAutocapitalizationType.none
        var spellCheckingType = UITextSpellCheckingType.no
        var smartQuotesType = UITextSmartQuotesType.no
        var smartDashesType = UITextSmartDashesType.no
        var smartInsertDeleteType = UITextSmartInsertDeleteType.no
        var returnKeyType = UIReturnKeyType.send

        let hasText = true // else Backspace does nothing
        override var canBecomeFirstResponder: Bool { true }

        @objc func tapped() { _ = becomeFirstResponder() }

        override func accessibilityActivate() -> Bool { becomeFirstResponder() }

        override func becomeFirstResponder() -> Bool {
            let now = super.becomeFirstResponder()
            if now { changed(true) }
            return now
        }

        override func resignFirstResponder() -> Bool {
            let gone = super.resignFirstResponder()
            if gone { changed(false) }
            return gone
        }

        func insertText(_ text: String) { self.text(text) }

        func deleteBackward() { backspace() }
    }
}

/// One finger moves, a tap clicks, two fingers scroll or right-click, and a tap that comes back holds.
private struct Surface: UIViewRepresentable {
    let touched: (Bool) -> Void
    let press: (String, Bool) -> Void
    let send: (Act?) -> Void

    func makeUIView(context: Context) -> Fingers {
        let view = Fingers()
        view.isMultipleTouchEnabled = true
        view.isAccessibilityElement = true
        view.accessibilityLabel = "Trackpad"
        view.accessibilityTraits = .allowsDirectInteraction
        return view
    }

    func updateUIView(_ view: Fingers, context: Context) {
        (view.touched, view.press, view.send) = (touched, press, send)
    }

    final class Fingers: UIView {
        var touched: (Bool) -> Void = { _ in }
        var press: (String, Bool) -> Void = { _, _ in }
        var send: (Act?) -> Void = { _ in }

        private let slop = 8.0 // a finger is never quite still
        private let tap = 0.3
        private var fingers: Set<UITouch> = []
        private var began = 0.0, at = 0.0, lastTap = -1.0
        private var far = 0.0
        private var most = 0
        private var drag = false
        private var rest = CGPoint.zero // scrolled less than a point

        override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
            let now = event?.timestamp ?? 0
            if fingers.isEmpty {
                (began, at, far, most, rest) = (now, now, 0, 0, .zero)
                drag = now - lastTap < tap
                touched(true)
            }
            fingers.formUnion(touches)
            most = max(most, fingers.count)
        }

        override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
            let now = event?.timestamp ?? 0
            let steps = fingers.map { (finger: UITouch) -> CGPoint in
                guard touches.contains(finger) else { return .zero }
                let (to, from) = (finger.location(in: self), finger.previousLocation(in: self))
                return CGPoint(x: to.x - from.x, y: to.y - from.y)
            }
            let dx = steps.map(\.x).reduce(0, +) / Double(max(1, steps.count))
            let dy = steps.map(\.y).reduce(0, +) / Double(max(1, steps.count))
            let way = hypot(dx, dy)
            far += way
            if far >= slop, way > 0 {
                if most == 1 {
                    if drag { press("Left", true) }
                    // Slow is precise, fast crosses the screen.
                    let gain = 1.2 * (0.8 + min(way / max(1, (now - at) * 1000), 3))
                    send(.move(dx * gain, dy * gain))
                } else if fingers.count >= 2 {
                    rest.x += dx
                    rest.y += dy
                    let (x, y) = (rest.x.rounded(.towardZero), rest.y.rounded(.towardZero))
                    rest.x -= x
                    rest.y -= y
                    if x != 0 || y != 0 { send(.scroll(Int(x), Int(y))) }
                }
            }
            at = now
        }

        override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
            fingers.subtract(touches)
            guard fingers.isEmpty else { return }
            let now = event?.timestamp ?? 0
            press("Left", false)
            touched(false)
            guard far < slop, now - began < tap, most <= 2 else { return }
            let button = most == 1 ? "Left" : "Right"
            press(button, true)
            press(button, false)
            if most == 1 { lastTap = now }
        }

        override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
            fingers.subtract(touches)
            guard fingers.isEmpty else { return }
            press("Left", false)
            touched(false)
        }
    }
}
