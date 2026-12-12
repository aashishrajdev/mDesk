import SwiftUI

@MainActor let isPhone = UIDevice.current.userInterfaceIdiom == .phone

/// The colors of apps/desktop/src/lib/tokens.css. Their contrast is checked in docs/design.md.
extension Color {
    static let bg = Color(dark: 0x0B0C0E, light: 0xF4F3EF)
    static let panel = Color(dark: 0x121418, light: 0xFFFFFF)
    static let raise = Color(dark: 0x1A1D22, light: 0xECEBE6)
    static let line = Color(dark: 0x262A30, light: 0xD9D7D0)
    static let ink = Color(dark: 0xECEDEF, light: 0x141517)
    static let muted = Color(dark: 0x9BA1A9, light: 0x5C6068)
    static let signal = Color(dark: 0xFF5A1F, light: 0xC73A0C)
    static let onSignal = Color(dark: 0x140803, light: 0xFFFFFF)
    static let danger = Color(dark: 0xFF6B7D, light: 0xB3173A)
    static let ok = Color(dark: 0x8FE36B, light: 0x1F7A1F)
    static let dot = Color(dark: 0x23272D, light: 0xCFCDC6)

    private init(dark: Int, light: Int) {
        self.init(uiColor: UIColor { traits in
            let hex = traits.userInterfaceStyle == .dark ? dark : light
            let part = { (shift: Int) in CGFloat(hex >> shift & 0xFF) / 255 }
            return UIColor(red: part(16), green: part(8), blue: part(0), alpha: 1)
        })
    }
}

let shape = RoundedRectangle(cornerRadius: 10)
let large = RoundedRectangle(cornerRadius: 14)

/// Small print in capitals, for states and units.
struct Readout: View {
    let text: String
    var color = Color.muted

    init(_ text: String, color: Color = .muted) {
        (self.text, self.color) = (text, color)
    }

    var body: some View {
        Text(text.uppercased()).font(.system(.caption, design: .monospaced)).kerning(0.5).foregroundStyle(color)
            .accessibilityLabel(text)
    }
}

struct Small: View {
    let text: String

    init(_ text: String) {
        self.text = text
    }

    var body: some View {
        Text(text).font(.subheadline).foregroundStyle(Color.muted).frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Something the user has to know or do.
struct Note: View {
    let text: String

    init(_ text: String) {
        self.text = text
    }

    var body: some View {
        Text(text).font(.subheadline).frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 12).padding(.vertical, 8).background(Color.raise, in: .rect(cornerRadius: 6))
    }
}

struct Look: ButtonStyle {
    enum Kind { case primary, plain, quiet, danger }
    var kind = Kind.plain
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        let strong = kind == .primary && enabled
        configuration.label
            .font(.body.weight(kind == .primary || kind == .danger ? .semibold : .regular))
            .multilineTextAlignment(.center)
            .foregroundStyle(strong ? Color.onSignal : !enabled ? .muted : kind == .danger ? .danger : .ink)
            .padding(.horizontal, 16).padding(.vertical, 8)
            .frame(maxWidth: .infinity, minHeight: 48)
            .background(strong ? Color.signal : kind == .quiet ? .raise : .panel, in: shape)
            .overlay { if !strong, kind != .quiet { shape.strokeBorder(kind == .danger ? Color.danger : .line) } }
            .contentShape(shape)
            .opacity(configuration.isPressed ? 0.6 : 1)
    }
}

extension ButtonStyle where Self == Look {
    static var primary: Look { Look(kind: .primary) }
    static var plainer: Look { Look() }
    static var quiet: Look { Look(kind: .quiet) }
    static var danger: Look { Look(kind: .danger) }
}

/// What goes one way between this device and a computer.
struct Flow<Content: View>: View {
    let from: String
    let to: String
    @ViewBuilder let content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Readout(from)
                Readout("→", color: .signal).accessibilityLabel("to")
                Readout(to, color: .ink)
            }
            .lineLimit(1).padding(.horizontal, 16).padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading).background(Color.raise)
            .accessibilityElement(children: .combine).accessibilityAddTraits(.isHeader)
            content
        }
        .background(Color.panel).clipShape(large).overlay(large.strokeBorder(Color.line))
    }
}

/// A line in a `Flow`: what it is, and what it does or still needs.
struct Line<Control: View>: View {
    let name: String
    let detail: String
    @ViewBuilder let control: Control

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(name)
                Small(detail)
            }
            control
        }
        .padding(.horizontal, 16).padding(.vertical, 10).frame(minHeight: 64)
    }
}

struct Divide: View {
    var body: some View { Color.line.frame(height: 1) }
}

/// On and off, the way mDesk shows it everywhere.
struct Segmented: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 0) {
            ForEach([true, false], id: \.self) { side in
                let here = side == configuration.isOn
                Readout(side ? "On" : "Off", color: here ? .bg : .muted).padding(.horizontal, 10).padding(.vertical, 7)
                    .background(here ? Color.ink : .clear)
            }
        }
        .clipShape(.rect(cornerRadius: 8)).overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(Color.line))
        .frame(minHeight: 44).contentShape(.rect)
        .onTapGesture { configuration.isOn.toggle() }
    }
}

/// A device on the desk.
struct Tile: View {
    let device: Device
    let detail: String
    var selected = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Circle().fill(device.linked || !device.paired ? Color.ok : .muted).frame(width: 8, height: 8)
                Readout(["mac": "macOS"][device.kind] ?? device.kind)
            }
            Text(device.name).font(.headline).lineLimit(2)
            Readout(detail)
        }
        .padding(16).frame(maxWidth: .infinity, minHeight: 112, alignment: .leading)
        .background(Color.panel, in: large)
        .overlay(large.strokeBorder(selected ? Color.signal : .line, lineWidth: selected ? 2 : 1))
        .contentShape(large)
        .accessibilityElement(children: .combine).accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }
}

struct Field: View {
    let label: String
    let hint: String
    @Binding var value: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Readout(label).accessibilityHidden(true)
            TextField(label, text: $value, prompt: Text(hint).foregroundStyle(Color.muted))
                .font(.system(.title3, design: .monospaced)).autocorrectionDisabled().textInputAutocapitalization(.never)
                .padding(.horizontal, 16).frame(minHeight: 52).background(Color.bg, in: shape).overlay(shape.strokeBorder(Color.line))
        }
    }
}

/// The desk's dot grid.
struct Dots: View {
    var body: some View {
        Canvas { context, size in
            for x in stride(from: 11, to: size.width, by: 22) {
                for y in stride(from: 11, to: size.height, by: 22) {
                    context.fill(Path(ellipseIn: CGRect(x: x - 1.2, y: y - 1.2, width: 2.4, height: 2.4)), with: .color(.dot))
                }
            }
        }
        .accessibilityHidden(true)
    }
}
