import Foundation

/// Finds computers, and lets them find this device. iOS keeps multicast to itself, so the core can't.
@MainActor
final class Nearby: NSObject, @preconcurrency NetServiceBrowserDelegate, @preconcurrency NetServiceDelegate {
    private static let type = "_mdesk._udp."
    private let browser = NetServiceBrowser()
    private var me: NetService?
    private var found: [NetService: String] = [:] // and their fingerprints, once they are known

    init(port: Int32, txt: [String: String]) {
        super.init()
        // Other devices know it by the start of its fingerprint.
        let me = NetService(domain: "local.", type: Self.type, name: String(txt["fp", default: ""].prefix(16)), port: port)
        me.setTXTRecord(NetService.data(fromTXTRecord: txt.mapValues { Data($0.utf8) }))
        me.publish()
        self.me = me
        browser.delegate = self
        browser.searchForServices(ofType: Self.type, inDomain: "local.")
    }

    /// With a new name in it.
    func say(_ txt: [String: String]) {
        me?.setTXTRecord(NetService.data(fromTXTRecord: txt.mapValues { Data($0.utf8) }))
    }

    func stop() {
        me?.stop()
        browser.stop()
        found.keys.forEach { $0.stop() }
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didFind service: NetService, moreComing: Bool) {
        found[service] = ""
        service.delegate = self
        service.resolve(withTimeout: 10)
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didRemove service: NetService, moreComing: Bool) {
        guard let fingerprint = found.removeValue(forKey: service), !fingerprint.isEmpty else { return }
        Task { try? await Core.ask("gone", ["fingerprint": fingerprint]) }
    }

    func netServiceBrowser(_ browser: NetServiceBrowser, didNotSearch errorDict: [String: NSNumber]) {
        Desk.shared.hidden = true
    }

    func netServiceDidResolveAddress(_ service: NetService) {
        guard found[service] != nil, let data = service.txtRecordData() else { return }
        let txt = NetService.dictionary(fromTXTRecord: data).compactMapValues { String(data: $0, encoding: .utf8) }
        found[service] = txt["fp"] ?? ""
        let addrs = (service.addresses ?? []).compactMap(Self.ipv4)
        guard !addrs.isEmpty else { return }
        Desk.shared.hidden = false
        Task { try? await Core.ask("found", ["txt": txt, "addrs": addrs, "port": service.port]) }
    }

    private static func ipv4(_ data: Data) -> String? {
        data.withUnsafeBytes { raw in
            guard raw.count >= MemoryLayout<sockaddr_in>.size else { return nil }
            let address = raw.loadUnaligned(as: sockaddr_in.self)
            guard address.sin_family == sa_family_t(AF_INET) else { return nil }
            return withUnsafeBytes(of: address.sin_addr) { $0.map(String.init).joined(separator: ".") }
        }
    }
}
