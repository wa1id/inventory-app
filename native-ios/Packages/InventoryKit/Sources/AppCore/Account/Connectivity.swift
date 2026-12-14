import Foundation
import HTTPTypes
import Network
import Observation
import OpenAPIRuntime

/// Whether the phone can reach Thuis right now (docs/thuis/cache-and-sync.md, "Offline"): the
/// system's network path, and the last request's outcome (a transport error means offline even
/// with a path, e.g. a captive Wi-Fi; any response means online again). Areas read it through
/// ``ThuisAccount/isOnline``; the shell draws the one offline line from it.
@MainActor
@Observable
public final class Connectivity {
    /// The system says there is a usable path.
    public private(set) var hasPath = true
    /// The last request failed in transport (no response at all).
    public private(set) var lastRequestFailed = false

    public var isOnline: Bool { hasPath && !lastRequestFailed }

    @ObservationIgnored private var monitor: NWPathMonitor?

    public init() {}

    /// Follows the system's network path until ``stopMonitoring()``.
    public func startMonitoring() {
        guard monitor == nil else { return }
        let monitor = NWPathMonitor()
        monitor.pathUpdateHandler = { [weak self] path in
            let satisfied = path.status == .satisfied
            Task { @MainActor in self?.pathChanged(satisfied) }
        }
        monitor.start(queue: DispatchQueue(label: "be.wystudio.thuis.path"))
        self.monitor = monitor
    }

    public func stopMonitoring() {
        monitor?.cancel()
        monitor = nil
    }

    /// The system's path changed. A new path also forgets the last transport failure: the next
    /// request says how things are.
    public func pathChanged(_ satisfied: Bool) {
        if satisfied != hasPath { lastRequestFailed = false }
        hasPath = satisfied
    }

    /// A request got a response (any status): the server is reachable.
    public func responded() {
        if lastRequestFailed { lastRequestFailed = false }
    }

    /// A request failed without a response.
    public func transportFailed() {
        if !lastRequestFailed { lastRequestFailed = true }
    }
}

/// Reports each request's outcome to ``Connectivity``. Cancelled requests (a screen that went
/// away) say nothing.
public struct ConnectivityMiddleware: ClientMiddleware {
    let connectivity: Connectivity

    public init(connectivity: Connectivity) {
        self.connectivity = connectivity
    }

    public func intercept(
        _ request: HTTPRequest,
        body: HTTPBody?,
        baseURL: URL,
        operationID: String,
        next: @Sendable (HTTPRequest, HTTPBody?, URL) async throws -> (HTTPResponse, HTTPBody?)
    ) async throws -> (HTTPResponse, HTTPBody?) {
        do {
            let result = try await next(request, body, baseURL)
            await connectivity.responded()
            return result
        } catch {
            if !Self.isCancellation(error) { await connectivity.transportFailed() }
            throw error
        }
    }

    static func isCancellation(_ error: any Error) -> Bool {
        if error is CancellationError { return true }
        if let error = error as? URLError, error.code == .cancelled { return true }
        if let error = error as? ClientError { return isCancellation(error.underlyingError) }
        return false
    }
}
