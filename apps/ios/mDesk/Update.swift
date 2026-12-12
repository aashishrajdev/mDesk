import SwiftUI

/// Comes in from the left when the logo is tapped.
struct SideMenu: View {
    let close: () -> Void
    @State private var status: String?
    @State private var page: URL?
    @State private var busy = false
    @State private var name = Desk.shared.name
    @State private var problem: String?

    private static let latest = URL(string: "https://api.github.com/repos/aashishrajdev/mDesk/releases/latest")!
    private let version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? ""

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 12) {
                Image("Logo").resizable().frame(width: 40, height: 40).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text("mDesk").font(.title3.bold())
                    Readout("Version \(version)")
                }
            }
            Button("Check for updates") { Task { await look() } }.buttonStyle(.primary).disabled(busy)
            if let status { Note(status) }
            if let page { Link("See it on GitHub", destination: page).buttonStyle(.plainer) }
            Divide()
            Field(label: "Name of this \(UIDevice.current.model)", hint: "", value: $name)
            Button("Save name", action: rename).buttonStyle(.plainer)
                .disabled(name == Desk.shared.name || name.trimmingCharacters(in: .whitespaces).isEmpty)
            if let problem { Note(problem) }
            Button("Close", action: close).buttonStyle(.quiet)
            Spacer()
        }
        .padding(20).frame(width: 300).frame(maxHeight: .infinity).background(Color.panel)
        .overlay(alignment: .trailing) { Color.line.frame(width: 1).ignoresSafeArea() }
        .accessibilityAddTraits(.isModal).accessibilityAction(.escape, close)
    }

    private func rename() {
        Task {
            do {
                try await Desk.shared.rename(name)
                (name, problem) = (Desk.shared.name, nil)
            } catch { problem = error.localizedDescription }
        }
    }

    private func look() async {
        (busy, page, status) = (true, nil, "Looking…")
        defer { busy = false }
        guard let (answer, _) = try? await URLSession.shared.data(from: Self.latest) else {
            status = "GitHub can't be reached."
            return
        }
        do {
            guard let update = try await Core.ask("update", ["text": String(decoding: answer, as: UTF8.self)]) as? Core.JSON,
                  let new = update["version"] as? String else {
                status = "This is the newest version."
                return
            }
            page = (update["url"] as? String).flatMap(URL.init)
            status = "mDesk \(new) is out. Apple lets no app install itself, so put it on this \(UIDevice.current.model) from your Mac, with Xcode."
        } catch { status = error.localizedDescription }
    }
}
