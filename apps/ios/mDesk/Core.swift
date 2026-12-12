import Foundation

/// The mDesk core, written in Rust (crates/phone).
enum Core {
    struct Failure: LocalizedError {
        let errorDescription: String?
    }

    typealias JSON = [String: Any]

    /// Waits for what is in there before it: never on the main thread.
    private static let queue = DispatchQueue(label: "core", attributes: .concurrent)

    /// Says why it can't start.
    static func start(dir: URL, name: String, downloads: URL, ipad: Bool) async throws {
        try await off {
            let why = mdesk_start(dir.path, name, downloads.path, ipad, { json in
                guard let json, let event = Core.parse(String(cString: json)) else { return }
                DispatchQueue.main.async { Desk.shared.on(event) }
            }, { data, size, key in
                Player.shared.show(UnsafeBufferPointer(start: data, count: size), key: key)
            }, { data, size in Speaker.shared.play(UnsafeBufferPointer(start: data, count: size)) })
            if let why = take(why) { throw Failure(errorDescription: why) }
        }
    }

    static func stop() async {
        try? await off { mdesk_stop() }
    }

    @discardableResult
    static func ask(_ command: String, _ args: JSON = [:]) async throws -> Any? {
        let args = try String(decoding: JSONSerialization.data(withJSONObject: args), as: UTF8.self)
        return try await off {
            let answer = take(mdesk_call(command, args)).flatMap(parse) ?? [:]
            if let error = answer["error"] as? String { throw Failure(errorDescription: error) }
            return answer["ok"]
        }
    }

    private static func parse(_ json: String) -> JSON? {
        try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? JSON
    }

    private static func take(_ text: UnsafeMutablePointer<CChar>?) -> String? {
        guard let text else { return nil }
        defer { mdesk_free(text) }
        return String(cString: text)
    }

    private static func off<T>(_ work: @escaping () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { done in
            queue.async { done.resume(with: Result(catching: work)) }
        }
    }
}
