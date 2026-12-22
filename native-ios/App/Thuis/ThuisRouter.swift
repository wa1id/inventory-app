import AppCore
import Foundation
import InventoryStrings
import Observation

/// A page pushed inside Account.
enum AccountPage: Hashable {
    case invite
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
    /// A computer that wants to open the admin site: asked before it is signed in.
    var browserQuestion: BrowserSignIn?
    var noticeDetail: NoticeDetail?
    var labelImport: LabelImportRequest?
    /// A one-line message the shell shows (returns not turned on, not an invite).
    var message: String?

    @ObservationIgnored weak var container: ThuisContainer?
    @ObservationIgnored private let config: ThuisConfig
    /// What arrived while signed out: handled after sign-in, in order.
    @ObservationIgnored private var waiting: [Waiting] = []
    /// A code that started the app, until the launch is over (``launched(_:)``).
    @ObservationIgnored private var waitingCode: ThuisRoute?
    /// The Inbox copy the import sheet was opened with: it goes however the sheet closes.
    @ObservationIgnored private var importFile: URL?
    /// When this process started: Inbox copies from before it belong to no flow.
    @ObservationIgnored private let launched = Date()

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
        case .invite, .browserSignIn:
            openCode(ThuisRoute(url: url, config: config))
        case .labelFile(let file):
            if scope == nil { waiting.append(.file(file)) } else { importLabel(file) }
        case .feature(let link):
            if scope == nil { waiting.append(.link(link)) } else { openFeatureLink(link) }
        case .ignored:
            break
        }
    }

    /// A QR code scanned on the sign-in screen or in Account: an invite, a computer's sign-in, or
    /// neither.
    func scanned(_ payload: String) {
        showsInviteScanner = false
        if let route = ThuisRoute.scanned(payload, config: config) {
            openCode(route)
        } else {
            message = L10n.Thuis.Invite.notAnInvite
        }
    }

    /// An invite or a computer's sign-in. A link that started the app waits until the Keychain is
    /// read: who is signed in decides what happens.
    private func openCode(_ route: ThuisRoute) {
        guard let container, container.session.state != .loading else {
            waitingCode = route
            return
        }
        switch route {
        case .invite(let code): openInvite(code)
        case .browserSignIn(let code): Task { await openBrowserSignIn(code) }
        case .labelFile, .feature, .ignored: break
        }
    }

    /// The launch is over, signed in or out: a code that started the app is handled now.
    func launched(_ container: ThuisContainer) {
        guard let route = waitingCode else { return }
        waitingCode = nil
        openCode(route)
    }

    private func openBrowserSignIn(_ code: String) async {
        guard let container else { return }
        guard let scope else {
            message = L10n.Thuis.BrowserSignIn.signInFirst
            return
        }
        guard scope.account.me?.user.isAdmin == true else {
            message = L10n.Thuis.BrowserSignIn.adminOnly
            return
        }
        do {
            browserQuestion = try await BrowserSignIn.look(code: code, client: container.client)
        } catch {
            message = Self.text(for: error, in: scope)
        }
    }

    /// The admin said yes: the computer opens the admin site within seconds.
    func approveBrowser(_ request: BrowserSignIn) {
        browserQuestion = nil
        guard let container, let scope else { return }
        Task {
            do {
                try await request.approve(client: container.client)
                message = L10n.Thuis.BrowserSignIn.done(browser: request.browser)
            } catch {
                message = Self.text(for: error, in: scope)
            }
        }
    }

    private static func text(for error: any Error, in scope: SignedInScope) -> String {
        (error as? ThuisProblem).map { scope.problemTexts.text(for: $0) } ?? L10n.Thuis.SignIn.unreachable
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
            Task { await container.session.join(code: code) }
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
            presentLabelImport(file)
        } else {
            message = L10n.Thuis.Routing.returnsOff
            Self.deleteInboxCopy(file)
        }
    }

    /// Shows the import sheet for `file`. A second label while one is up takes its place: the
    /// first one's copy goes.
    func presentLabelImport(_ file: URL) {
        if let previous = importFile, previous != file { Self.deleteInboxCopy(previous) }
        importFile = file
        labelImport = LabelImportRequest(file: file)
    }

    /// The import flow is done or cancelled.
    func labelImportFinished() {
        labelImport = nil
    }

    /// The import sheet closed: by the flow's own buttons, a swipe, or the session ending. The
    /// label's copy goes either way (core.md: "deleted once its upload succeeded or the person
    /// cancelled"); a sheet replaced by the next label keeps that one's.
    func labelImportDismissed() {
        guard labelImport == nil, let file = importFile else { return }
        importFile = nil
        Self.deleteInboxCopy(file)
    }

    /// "Open in" copies live in `Documents/Inbox`; nothing else is ever deleted here.
    static func deleteInboxCopy(_ file: URL) {
        guard let inbox = inboxDirectory() else { return }
        guard file.standardizedFileURL.path.hasPrefix(inbox.standardizedFileURL.path + "/") else { return }
        try? FileManager.default.removeItem(at: file)
    }

    static func inboxDirectory() -> URL? {
        FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first?
            .appending(path: "Inbox", directoryHint: .isDirectory)
    }

    /// Deletes the copies in `inbox` that no flow holds: a label that arrived while signed out
    /// before the app was quit (`waiting` lives in memory only), or a flow a crash cut off.
    /// Only files from before `cutoff` (this process's start) go, and never one in `keeping`, so
    /// a label on its way in now is left alone.
    static func sweepInbox(_ inbox: URL, keeping: Set<URL>, before cutoff: Date) {
        let keys: [URLResourceKey] = [.creationDateKey, .contentModificationDateKey]
        let kept = Set(keeping.map { $0.standardizedFileURL.path })
        let files = (try? FileManager.default.contentsOfDirectory(at: inbox, includingPropertiesForKeys: keys)) ?? []
        for file in files where !kept.contains(file.standardizedFileURL.path) {
            let values = try? file.resourceValues(forKeys: Set(keys))
            // The newer of the two: a copy may carry its source's modification date.
            let dates = [values?.creationDate, values?.contentModificationDate].compactMap { $0 }
            guard let newest = dates.max(), newest < cutoff else { continue }
            try? FileManager.default.removeItem(at: file)
        }
    }

    /// The Inbox sweep for this process, once what waited is handled.
    private func sweepInbox() {
        guard let inbox = Self.inboxDirectory() else { return }
        var keeping: Set<URL> = []
        for case .file(let file) in waiting { keeping.insert(file) }
        if let importFile { keeping.insert(importFile) }
        Self.sweepInbox(inbox, keeping: keeping, before: launched)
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
        if kind.hasPrefix("printing.") {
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
            if let invite = question.invite { await container.session.join(code: invite) }
        }
    }

    /// Account's pages (a `NavigationStack` path, so a link can open one).
    var accountPath: [AccountPage] = []

    /// The session ended (signed out, revoked, expired): nothing the last person had open comes
    /// back for whoever signs in next. A label import that was cut off is dropped with its copy,
    /// never uploaded into the next person's space.
    func sessionEnded() {
        labelImport = nil
        labelImportDismissed()
        showsAccount = false
        accountPath = []
        signOutQuestion = nil
        browserQuestion = nil
        noticeDetail = nil
    }

    /// Signed in: what waited is handled now.
    func signedIn() {
        selectedTab = .home
        #if DEBUG
        if let tab = ThuisDevLaunch.tab { selectedTab = tab }
        switch ThuisDevLaunch.show {
        case "account": showsAccount = true
        case "invite": accountPath = [.invite]; showsAccount = true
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
        sweepInbox()
    }
}
