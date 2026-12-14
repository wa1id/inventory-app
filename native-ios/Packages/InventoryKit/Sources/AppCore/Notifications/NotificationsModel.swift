import Foundation
import InventoryStrings
import Observation
import OpenAPIRuntime
import ThuisAPI

/// One notification as Home lists it.
public struct ThuisNotification: Sendable, Hashable, Identifiable {
    public var id: String
    public var kind: String
    public var title: String
    public var body: String
    public var createdAt: Date
    public var isUnread: Bool
    public var spaceID: String?
    /// `data` as JSON, for ``ThuisNotificationRef``.
    public var data: Data

    public var ref: ThuisNotificationRef { ThuisNotificationRef(id: id, kind: kind, data: data) }

    public init(id: String, kind: String, title: String, body: String, createdAt: Date, isUnread: Bool, spaceID: String? = nil, data: Data = Data("{}".utf8)) {
        self.id = id
        self.kind = kind
        self.title = title
        self.body = body
        self.createdAt = createdAt
        self.isUnread = isUnread
        self.spaceID = spaceID
        self.data = data
    }

    /// The server's notification with the app's own words for its kind.
    public init(_ item: Components.Schemas.PageNotification.ItemsPayloadPayload, language: String) {
        let text = NotificationText(kind: item.kind, locArgs: item.locArgs, title: item.title, body: item.body, language: language)
        self.init(
            id: item.id,
            kind: item.kind,
            title: text.title,
            body: text.body,
            createdAt: item.createdAt,
            isUnread: item.readAt == nil,
            spaceID: item.spaceId,
            data: (try? JSONEncoder().encode(item.data)) ?? Data("{}".utf8)
        )
    }
}

/// The app's text for a notification kind (docs/thuis/core.md, "Notifications"): the contracts
/// table, `identity.person_joined` and the five `system.*` kinds, filled with `loc_args`. A kind
/// this build does not know shows the server's English text to English readers and a plain Dutch
/// line otherwise.
public struct NotificationText: Sendable, Hashable {
    public var title: String
    public var body: String

    public init(kind: String, locArgs: [String], title serverTitle: String, body serverBody: String, language: String) {
        func arg(_ index: Int) -> String { locArgs.indices.contains(index) ? locArgs[index] : "" }
        typealias N = L10n.Thuis.Notifications
        switch kind {
        case "printing.job_printed": (title, body) = (N.Printing.JobPrinted.title, N.Printing.JobPrinted.body)
        case "printing.job_expired": (title, body) = (N.Printing.JobExpired.title, N.Printing.JobExpired.body)
        case "printing.job_failed": (title, body) = (N.Printing.JobFailed.title, N.Printing.JobFailed.body)
        case "returns.drop_off_due": (title, body) = (N.Returns.DropOffDue.title, N.Returns.DropOffDue.body(display: arg(0)))
        case "returns.refund_due": (title, body) = (N.Returns.RefundDue.title, N.Returns.RefundDue.body(display: arg(0)))
        case "returns.refund_due_yesterday":
            (title, body) = (N.Returns.RefundDueYesterday.title, N.Returns.RefundDueYesterday.body(display: arg(0)))
        case "returns.refund_overdue":
            (title, body) = (N.Returns.RefundOverdue.title, N.Returns.RefundOverdue.body(display: arg(0), daysLate: arg(1)))
        case "identity.person_joined":
            (title, body) = (N.Identity.PersonJoined.title(name: arg(0)), N.Identity.PersonJoined.body)
        case "system.backup_failed":
            title = N.System.BackupFailed.title
            switch arg(0) {
            case "check": body = N.System.BackupFailed.bodyCheck
            case "restore_test": body = N.System.BackupFailed.bodyRestoreTest
            default: body = N.System.BackupFailed.body(job: Self.job(arg(0)))
            }
        case "system.backup_overdue":
            (title, body) = (N.System.BackupOverdue.title, N.System.BackupOverdue.body(job: Self.job(arg(0)), hours: arg(1)))
        case "system.backup_recovered":
            (title, body) = (N.System.BackupRecovered.title, N.System.BackupRecovered.body(job: Self.job(arg(0))))
        case "system.storage_low": (title, body) = (N.System.StorageLow.title, N.System.StorageLow.body)
        case "system.storage_recovered": (title, body) = (N.System.StorageRecovered.title, N.System.StorageRecovered.body)
        default:
            if language == "nl" {
                (title, body) = (N.unknown, "")
            } else {
                (title, body) = (serverTitle, serverBody)
            }
        }
    }

    /// A backup job (`data.job`) in words.
    static func job(_ key: String) -> String {
        typealias J = L10n.Thuis.Notifications.System.Jobs
        switch key {
        case "dump": return J.dump
        case "predump": return J.predump
        case "offsite": return J.offsite
        case "check": return J.check
        case "restore_test": return J.restoreTest
        default: return J.other
        }
    }

    /// Kinds whose notification only explains itself (no screen to open).
    public static func isSystem(_ kind: String) -> Bool { kind.hasPrefix("system.") }
}

/// Home's notifications list and the unread count (core.md, "Notifications"). The count follows
/// `notification.created`/`notification.read` events; the list reloads when Home shows it.
@MainActor
@Observable
public final class NotificationsModel {
    public private(set) var items: [ThuisNotification] = []
    public private(set) var unread = 0
    /// The last list load failed (offline): Home says so above whatever it had.
    public private(set) var loadFailed = false
    /// Home is on screen: events reload the list too, not only the count.
    public var isVisible = false

    @ObservationIgnored private let client: Client
    @ObservationIgnored private let language: String
    @ObservationIgnored private var loading: Task<Void, Never>?

    public static let pageSize: Int32 = 50

    public init(client: Client, language: String) {
        self.client = client
        self.language = language
    }

    /// Loads the newest page and the count.
    public func load() async {
        if let loading { return await loading.value }
        let task = Task {
            async let count: Void = refreshCount()
            do {
                let page = try await client.eventsNotificationsList(query: .init(limit: Self.pageSize)).value { try $0.ok.body.json }
                items = page.items.map { ThuisNotification($0, language: language) }
                loadFailed = false
            } catch {
                loadFailed = true
            }
            await count
        }
        loading = task
        await task.value
        loading = nil
    }

    public func refreshCount() async {
        if let count = try? await client.eventsNotificationsCount().value({ try $0.ok.body.json }) {
            unread = Int(count.unread)
        }
    }

    /// Marks one read (opening it does this). Shown read at once; the server's answer is not waited for.
    public func markRead(_ id: String) async {
        guard let index = items.firstIndex(where: { $0.id == id }), items[index].isUnread else { return }
        items[index].isUnread = false
        unread = max(0, unread - 1)
        _ = try? await client.eventsNotificationsRead(path: .init(id: id)).value { _ = try $0.noContent }
    }

    public func markAllRead() async {
        for index in items.indices { items[index].isUnread = false }
        unread = 0
        _ = try? await client.eventsNotificationsReadAll().value { _ = try $0.ok }
        await refreshCount()
    }

    /// An event stream message: notifications changed, or too much was missed.
    public func receive(_ message: EventStreamMessage) {
        let relevant: Bool = switch message {
        case .event(let event): event.type == "notification.created" || event.type == "notification.read"
        case .reset: true
        case .closed: false
        }
        guard relevant else { return }
        Task { isVisible ? await load() : await refreshCount() }
    }

    /// Sign-out: forget everything.
    public func clear() {
        items = []
        unread = 0
        loadFailed = false
    }
}
