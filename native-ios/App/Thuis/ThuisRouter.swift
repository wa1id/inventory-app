import AppCore
import Foundation
import InventoryStrings
import Observation

/// A page pushed inside Account.
enum AccountPage: Hashable {
    case sessions
    case privacy
}

/// A tab of the outer shell (core.md, "Tab bar").
enum ThuisTab: Hashable {
    case home
    case module(ThuisModuleKey)
}

/// The sign-out question (sign-in.md; the drafts question, cache-and-sync.md).
struct SignOutQuestion: Identifiable {
    let id = UUID()
    let title: String
    let message: String
    let confirm: String
    /// An invite to run once signed out (an invite opened while someone is signed in).
    let invite: String?
}

/// A `system.*` notification opened: its text and where the details are.
struct NoticeDetail: Identifiable {
    let id = UUID()
    let title: String
    let message: String
}

/// A label file on its way to the import flow.
struct LabelImportRequest: Identifiable {
    let id = UUID()
    let file: URL
}

/// Every URL, quick action and notification tap of the app (core.md, "Routing"), and the shell's
/// presentation state (selected tab, Account, the questions it asks).
@MainActor
@Observable
final class ThuisRouter {
    var selectedTab: ThuisTab = .home
    var showsAccount = false
    var showsInviteScanner = false
    var signOutQuestion: SignOutQuestion?
    var noticeDetail: NoticeDetail?
    var labelImport: LabelImportRequest?
    /// A one-line message the shell shows (returns not turned on, not an invite).
    var message: String?

    @ObservationIgnored weak var container: ThuisContainer?
    @ObservationIgnored private let config: ThuisConfig
    /// What arrived while signed out: handled after sign-in, in order.
    @ObservationIgnored private var waiting: [Waiting] = []

    private enum Waiting {
        case file(URL)
        case link(URL)
        case quickAction(String)
    }

    init(config: ThuisConfig) {
        self.config = config
    }

    private var scope: SignedInScope? { container?.scope }

    // MARK: URLs

    func open(_ url: URL) {
        switch ThuisRoute(url: url, config: config) {
        case .signInCallback(let callback):
            Task { await container?.signIn.handle(callback) }
        case .invite(let code):
            openInvite(code)
        case .labelFile(let file):
            if scope == nil { waiting.append(.file(file)) } else { importLabel(file) }
        case .feature(let link):
            if scope == nil { waiting.append(.link(link)) } else { openFeatureLink(link) }
        case .ignored:
            break
        }
    }

    /// A QR code scanned on the sign-in screen or in Account: an invite, or "not an invite".
    func scanned(_ payload: String) {
        showsInviteScanner = false
        if let code = ThuisRoute.inviteCode(scanned: payload, config: config) {
            openInvite(code)
        } else {
            message = L10n.Thuis.Invite.notAnInvite
        }
    }

    private func openInvite(_ code: String) {
        guard let container else { return }
        if let scope {
            let name = scope.account.me?.user.displayName ?? ""
            let unsent = container.unsentCount()
            var text = L10n.Thuis.Invite.switchBody(name: name)
            if unsent > 0 { text += "\n\n" + L10n.Thuis.Account.unsent(count: unsent) }
            signOutQuestion = SignOutQuestion(
                title: L10n.Thuis.Invite.switchTitle,
                message: text,
                confirm: L10n.Thuis.Invite.switchConfirm,
                invite: code
            )
        } else {
            Task { await container.signIn.start(invite: code) }
        }
    }

    private func openFeatureLink(_ url: URL) {
        guard let scope else { return }
        for part in scope.parts where part.feature.open(url) {
            selectedTab = .module(part.feature.key)
            return
        }
    }

    // MARK: Files

    private func importLabel(_ file: URL) {
        guard let scope else { return }
        let returnsOn = scope.account.modules.contains { $0.key == .returns }
        if returnsOn, let views = scope.feature(.returns)?.views,
           views.importLabel(file, finished: {}) != nil {
            selectedTab = .module(.returns)
            labelImport = LabelImportRequest(file: file)
        } else {
            message = L10n.Thuis.Routing.returnsOff
            Self.deleteInboxCopy(file)
        }
    }

    /// The import flow is done or cancelled.
    func labelImportFinished() {
        labelImport = nil
    }

    /// "Open in" copies live in `Documents/Inbox`; nothing else is ever deleted here.
    static func deleteInboxCopy(_ file: URL) {
        guard let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first else { return }
        let inbox = documents.appending(path: "Inbox", directoryHint: .isDirectory).standardizedFileURL.path
        guard file.standardizedFileURL.path.hasPrefix(inbox + "/") else { return }
        try? FileManager.default.removeItem(at: file)
    }

    // MARK: Quick actions

    func quickAction(_ type: String) {
        guard let scope else {
            waiting.removeAll { if case .quickAction = $0 { true } else { false } }
            waiting.append(.quickAction(type))
            return
        }
        for part in scope.parts where part.feature.handleQuickAction(type) {
            selectedTab = .module(part.feature.key)
            return
        }
    }

    // MARK: Notifications

    func openNotification(_ notification: ThuisNotification) {
        guard let scope else { return }
        Task { await scope.notifications.markRead(notification.id) }
        let kind = notification.kind
        if kind.hasPrefix("printing.") || kind.hasPrefix("returns.") {
            if let returns = scope.feature(.returns), returns.feature.open(notification: notification.ref) {
                selectedTab = .module(.returns)
            }
        } else if kind == "identity.person_joined" {
            showsAccount = true
        } else if NotificationText.isSystem(kind) {
            noticeDetail = NoticeDetail(
                title: notification.title,
                message: [notification.body, L10n.Thuis.Notifications.System.details].filter { !$0.isEmpty }.joined(separator: "\n\n")
            )
        } else {
            for part in scope.parts where part.feature.open(notification: notification.ref) {
                selectedTab = .module(part.feature.key)
                return
            }
        }
    }

    // MARK: Session

    /// Account's "Sign out": the question first (with the drafts count when there are drafts).
    func askToSignOut() {
        guard let container else { return }
        let unsent = container.unsentCount()
        signOutQuestion = SignOutQuestion(
            title: L10n.Thuis.Account.signOutTitle,
            message: unsent > 0 ? L10n.Thuis.Account.unsent(count: unsent) : L10n.Thuis.Account.signOutBody,
            confirm: L10n.Thuis.Account.signOut,
            invite: nil
        )
    }

    func signOutConfirmed(_ question: SignOutQuestion) {
        guard let container else { return }
        signOutQuestion = nil
        showsAccount = false
        Task {
            await container.session.signOut()
            if let invite = question.invite { await container.signIn.start(invite: invite) }
        }
    }

    /// Account's pages (a `NavigationStack` path, so a link can open one).
    var accountPath: [AccountPage] = []

    /// Signed in: what waited is handled now.
    func signedIn() {
        selectedTab = .home
        #if DEBUG
        if let tab = ThuisDevLaunch.tab { selectedTab = tab }
        switch ThuisDevLaunch.show {
        case "account": showsAccount = true
        case "sessions": accountPath = [.sessions]; showsAccount = true
        case "privacy": accountPath = [.privacy]; showsAccount = true
        case "scanner": showsInviteScanner = true
        default: break
        }
        #endif
        let waiting = waiting
        self.waiting = []
        for item in waiting {
            switch item {
            case .file(let file): importLabel(file)
            case .link(let link): openFeatureLink(link)
            case .quickAction(let type): quickAction(type)
            }
        }
    }
}
