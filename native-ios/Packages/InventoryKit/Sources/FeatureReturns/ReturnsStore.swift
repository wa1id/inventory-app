import AppCore
import Foundation
import Observation
import ThuisAPI

/// Where loading something stands.
public enum ReturnsLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded
    /// The last request failed; what is shown (if anything) came from the phone.
    case failed(ReturnsFailure)

    public var failure: ReturnsFailure? {
        if case .failed(let failure) = self { failure } else { nil }
    }
}

/// One opened case: the case, its label and its history.
public struct ReturnsCaseView: Sendable, Equatable {
    public var value: ReturnsCase
    public var label: Components.Schemas.ReturnsLabel?
    public var timeline: [ReturnsTimelineEntry]
    /// When the server last sent it.
    public var fetchedAt: Date
}

/// The returns screens' data (docs/thuis/returns.md): the list in the server's `due` order with
/// paging, the money summary and each opened case with its timeline, kept in the cache for an
/// instant, offline, read-only view. Every case is kept once, by id: the newest copy (highest
/// `version`) wins wherever it came from (a list page, an action's answer, a refetch).
@MainActor
@Observable
public final class ReturnsStore {
    public let api: ReturnsAPI
    @ObservationIgnored let cache: ReturnsCacheStore
    @ObservationIgnored let account: any ThuisAccount
    @ObservationIgnored let clock: @Sendable () -> Date
    @ObservationIgnored let sleep: @Sendable (Duration) async throws -> Void

    /// Every case this session has seen, newest copy by id.
    public private(set) var cases: [String: ReturnsCase] = [:]

    // MARK: The list

    public private(set) var filter: ReturnsFilter = .open
    /// The shown list's ids, in the server's order.
    public private(set) var listIDs: [String] = []
    public private(set) var nextAfter: String?
    public private(set) var listState: ReturnsLoadState = .idle
    /// When the shown list was loaded from the server (nil before the first load).
    public private(set) var listUpdatedAt: Date?
    /// The shown list is the phone's copy: the last refresh did not reach the server.
    public private(set) var listIsCached = false
    public private(set) var isLoadingMore = false
    public private(set) var loadMoreFailure: ReturnsFailure?
    /// The selection the list was loaded for.
    public private(set) var listSelection: SpaceSelection?

    // MARK: The summary

    /// The money summary of the current selection: with one space chosen, that space's own
    /// (returns.md, "One summary for one space"). Nil until one is loaded for this selection,
    /// so a card never shows another selection's figures while the switcher changes.
    public var summary: ReturnsSummary? { shownSummary?.matches(account.selection)?.value }
    /// When ``summary`` was loaded from the server.
    public var summaryUpdatedAt: Date? { shownSummary?.matches(account.selection)?.fetchedAt }
    private var shownSummary: SelectedSummary?

    // MARK: Opened cases

    public private(set) var details: [String: ReturnsCaseView] = [:]
    public private(set) var detailStates: [String: ReturnsLoadState] = [:]
    /// Opened cases the server no longer has (404): deleted, or no longer shared.
    public private(set) var gone: Set<String> = []
    /// Cases on screen, refreshed by events.
    @ObservationIgnored var onScreen: [String: Int] = [:]

    @ObservationIgnored private var listGeneration = 0
    /// How many pages the shown list holds: a refresh loads that many again, so the rows further
    /// down and the place in the list stay when an event or an action refreshes it.
    @ObservationIgnored private(set) var pagesShown = 1
    /// The most pages a refresh loads again (500 returns); a longer list is cut back to that.
    nonisolated static let maxRefreshPages = 10
    @ObservationIgnored private var refreshTask: Task<Void, Never>?
    @ObservationIgnored private var started = false

    public init(
        client: Client,
        cache: ThuisCache,
        account: any ThuisAccount,
        clock: @escaping @Sendable () -> Date = { Date() },
        sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) }
    ) {
        self.api = ReturnsAPI(client: client)
        self.cache = ReturnsCacheStore(writer: cache.writer)
        self.account = account
        self.clock = clock
        self.sleep = sleep
    }

    /// The shown list's cases, in order.
    public var rows: [ReturnsCase] { listIDs.compactMap { cases[$0] } }

    /// Whether the person may add returns somewhere (the "+" menu).
    public var mayAdd: Bool {
        guard let me = account.me else { return false }
        return !me.writableSpaces(for: "returns.write").isEmpty
    }

    // MARK: Loading the list

    /// Shows `filter`: the phone's copy at once, then the server's.
    public func show(filter: ReturnsFilter) async {
        guard filter != self.filter || listSelection != account.selection else { return }
        self.filter = filter
        await load()
    }

    /// Loads the list and the summary for the current filter and selection: the cached copy
    /// first (instant), then the server's.
    public func load() async {
        let selection = account.selection
        let key = ReturnsCacheStore.listKey(filter, selection)
        if listKeyLoaded != key {
            listGeneration += 1
            let generation = listGeneration
            listKeyLoaded = key
            listSelection = selection
            nextAfter = nil
            pagesShown = 1
            loadMoreFailure = nil
            let cachedList = await cache.list(key)
            let cachedRows = await cache.cases(ids: cachedList?.ids ?? [])
            let cachedSummary = await cache.summary(ReturnsCacheStore.selectionKey(selection))
            guard generation == listGeneration else { return }
            for row in cachedRows.values { keep(row.value) }
            listIDs = cachedList?.ids.filter { cases[$0] != nil } ?? []
            listUpdatedAt = cachedList?.fetchedAt
            listIsCached = cachedList != nil
            listState = cachedList == nil ? .loading : .loaded
            shownSummary = cachedSummary.map { SelectedSummary(selection: selection, value: $0.0, fetchedAt: $0.1) }
        }
        await refresh()
    }

    @ObservationIgnored private var listKeyLoaded: String?

    /// Loads the list and the summary again (pull to refresh, events, after an action): the first
    /// page and as many after it as were shown (``pagesShown``), so a refresh keeps the rows
    /// further down, the place in the list and the phone's copy of every page shown.
    public func refresh() async {
        let selection = account.selection
        let filter = self.filter
        listGeneration += 1
        let generation = listGeneration
        if listIDs.isEmpty { listState = .loading }
        async let pagesResult = loadPages(filter: filter, selection: selection, count: min(pagesShown, Self.maxRefreshPages))
        async let summaryResult = loadSummary(selection: selection)
        let (pages, newSummary) = await (pagesResult, summaryResult)
        guard generation == listGeneration else { return }
        let now = clock()
        switch pages {
        case .success(let pages):
            for c in pages.items { keep(c) }
            listIDs = pages.items.map(\.id)
            nextAfter = pages.nextAfter
            pagesShown = pages.count
            listState = .loaded
            listUpdatedAt = now
            listIsCached = false
            // A later page that failed: the rows so far are fresh; scrolling on retries it.
            loadMoreFailure = pages.laterFailure
            await cache.storeCases(pages.items, at: now)
            await cache.storeList(ReturnsCacheStore.listKey(filter, selection), ids: listIDs, nextAfter: pages.nextAfter, at: now)
        case .failure(let failure):
            listState = .failed(failure)
            listIsCached = listUpdatedAt != nil
        }
        if case .success(let fresh) = newSummary {
            shownSummary = SelectedSummary(selection: selection, value: fresh, fetchedAt: now)
            await cache.storeSummary(ReturnsCacheStore.selectionKey(selection), fresh, at: now)
        }
    }

    /// The summary alone (Home's card): the phone's copy at once, then the server's. An answer
    /// for a selection the switcher has left is kept in the cache only.
    public func loadSummary() async {
        let selection = account.selection
        let key = ReturnsCacheStore.selectionKey(selection)
        if summary == nil, let (cached, at) = await cache.summary(key), account.selection == selection {
            shownSummary = SelectedSummary(selection: selection, value: cached, fetchedAt: at)
        }
        if case .success(let fresh) = await loadSummary(selection: selection) {
            let now = clock()
            await cache.storeSummary(key, fresh, at: now)
            guard account.selection == selection else { return }
            shownSummary = SelectedSummary(selection: selection, value: fresh, fetchedAt: now)
        }
    }

    /// The next page, when there is one. A `returns.list_restart` (the cursor no longer points
    /// into this list) loads the first page again.
    public func loadMore() async {
        guard let after = nextAfter, !isLoadingMore else { return }
        let selection = account.selection
        let filter = self.filter
        let generation = listGeneration
        isLoadingMore = true
        defer { isLoadingMore = false }
        let result = await loadPage(filter: filter, selection: selection, after: after)
        guard generation == listGeneration else { return }
        switch result {
        case .success(let page):
            let merged = Self.merge(rows, page.items)
            for c in page.items { keep(c) }
            listIDs = merged.map(\.id)
            nextAfter = page.nextAfter
            pagesShown += 1
            loadMoreFailure = nil
            let now = clock()
            await cache.storeCases(page.items, at: now)
            // The phone's copy holds every page shown, so offline shows what was seen.
            await cache.storeList(ReturnsCacheStore.listKey(filter, selection), ids: listIDs, nextAfter: page.nextAfter, at: listUpdatedAt ?? now)
        case .failure(let failure) where failure.reason == "returns.list_restart":
            nextAfter = nil
            await refresh()
        case .failure(let failure):
            loadMoreFailure = failure
        }
    }

    /// Joins a page onto what is shown. A case seen twice keeps its newest copy (by `version`);
    /// a newer copy takes the place the newer page gives it, an older or equal one is dropped.
    nonisolated public static func merge(_ shown: [ReturnsCase], _ page: [ReturnsCase]) -> [ReturnsCase] {
        var result = shown
        var index: [String: Int] = [:]
        for (i, c) in result.enumerated() { index[c.id] = i }
        for c in page {
            if let at = index[c.id] {
                guard c.version > result[at].version else { continue }
                result.remove(at: at)
                result.append(c)
            } else {
                result.append(c)
            }
            index = [:]
            for (i, c) in result.enumerated() { index[c.id] = i }
        }
        return result
    }

    private func loadPage(filter: ReturnsFilter, selection: SpaceSelection, after: String?) async -> Result<ReturnsPage, ReturnsFailure> {
        do { return .success(try await api.list(filter: filter, selection: selection, after: after)) } catch { return .failure(error) }
    }

    /// The first `count` pages of a list, joined (newest copy by id).
    struct Pages: Sendable {
        var items: [ReturnsCase]
        var nextAfter: String?
        /// How many pages came.
        var count: Int
        /// A page after the first that failed; the pages before it stand.
        var laterFailure: ReturnsFailure?
    }

    /// Loads the first page, then follows `next_after` until `count` pages came or the list
    /// ends. Fails only when the first page does.
    private func loadPages(filter: ReturnsFilter, selection: SpaceSelection, count: Int) async -> Result<Pages, ReturnsFailure> {
        var pages = Pages(items: [], nextAfter: nil, count: 0)
        var after: String?
        repeat {
            switch await loadPage(filter: filter, selection: selection, after: after) {
            case .success(let page):
                pages.items = Self.merge(pages.items, page.items)
                pages.nextAfter = page.nextAfter
                pages.count += 1
                after = page.nextAfter
            case .failure(let failure):
                guard pages.count > 0 else { return .failure(failure) }
                pages.laterFailure = failure
                return .success(pages)
            }
        } while after != nil && pages.count < max(1, count)
        return .success(pages)
    }

    private func loadSummary(selection: SpaceSelection) async -> Result<ReturnsSummary, ReturnsFailure> {
        do { return .success(try await api.summary(selection: selection)) } catch { return .failure(error) }
    }

    // MARK: One case

    /// The case as known now (newest copy), from memory.
    public func value(_ id: String) -> ReturnsCase? { cases[id] }

    /// Opens a case: the phone's copy at once, then the server's case, label and timeline.
    public func loadCase(_ id: String) async {
        if details[id] == nil, let cached = await cache.caseRow(id: id) {
            keep(cached.value)
            details[id] = ReturnsCaseView(value: cases[id] ?? cached.value, label: cached.label, timeline: cached.timeline ?? [], fetchedAt: cached.fetchedAt)
        }
        if details[id] == nil { detailStates[id] = .loading }
        await refreshCase(id)
    }

    /// Loads a case and its timeline from the server.
    public func refreshCase(_ id: String) async {
        let api = self.api
        async let detailCall = Self.loadDetail(api, id)
        async let timelineCall: [ReturnsTimelineEntry]? = try? await api.timeline(caseID: id)
        let (detailResult, timeline) = await (detailCall, timelineCall)
        switch detailResult {
        case .success(let detail):
            apply(detail, timeline: timeline ?? details[id]?.timeline ?? [])
            await flush()
            detailStates[id] = .loaded
            gone.remove(id)
        case .failure(let failure):
            if failure.isNotFound {
                forget(id)
                gone.insert(id)
            }
            detailStates[id] = .failed(failure)
        }
    }

    nonisolated static func loadDetail(_ api: ReturnsAPI, _ id: String) async -> Result<ReturnsCaseDetail, ReturnsFailure> {
        do { return .success(try await api.detail(caseID: id)) } catch { return .failure(error) }
    }

    /// An action's or the import's answer: the case (newest copy wins) and its label.
    public func apply(_ detail: ReturnsCaseDetail, timeline: [ReturnsTimelineEntry]? = nil) {
        let c = detail._case
        keep(c)
        let newest = cases[c.id] ?? c
        let now = clock()
        let history = timeline ?? details[c.id]?.timeline ?? []
        if newest.version == c.version || details[c.id] == nil {
            details[c.id] = ReturnsCaseView(value: newest, label: detail.label, timeline: history, fetchedAt: now)
        }
        gone.remove(c.id)
        let label = detail.label
        let cache = self.cache
        let previous = lastWrite
        lastWrite = Task {
            await previous?.value
            await cache.storeDetail(newest, label: label, timeline: timeline, at: now)
        }
    }

    @ObservationIgnored private var lastWrite: Task<Void, Never>?

    /// Waits for the cache writes started so far.
    public func flush() async {
        await lastWrite?.value
    }

    /// Keeps `c` when it is newer than the copy held (or the first).
    func keep(_ c: ReturnsCase) {
        if let held = cases[c.id], held.version > c.version { return }
        if cases[c.id] != c { cases[c.id] = c }
        if var detail = details[c.id], detail.value.version <= c.version, detail.value != c {
            detail.value = c
            details[c.id] = detail
        }
    }

    /// Drops a case everywhere (deleted, 404).
    public func forget(_ id: String) {
        cases[id] = nil
        details[id] = nil
        listIDs.removeAll { $0 == id }
        let cache = self.cache
        let previous = lastWrite
        lastWrite = Task {
            await previous?.value
            await cache.deleteCase(id: id)
        }
    }

    /// A deleted case came back (restore): shown again at once, its place set by the next refresh.
    func restored(_ detail: ReturnsCaseDetail) {
        gone.remove(detail._case.id)
        apply(detail)
    }

    // MARK: Screens and events

    /// A case screen appeared or went away: events refresh the cases on screen.
    public func caseScreen(_ id: String, visible: Bool) {
        onScreen[id, default: 0] += visible ? 1 : -1
        if onScreen[id, default: 0] <= 0 { onScreen[id] = nil }
    }

    /// Something changed on the server (an event, an action, a print): refreshes the list, the
    /// summary and the cases on screen once things settle (half a second), not per event.
    public func changed(caseIDs: Set<String> = []) {
        pendingCases.formUnion(caseIDs)
        refreshTask?.cancel()
        refreshTask = Task { [weak self] in
            try? await self?.sleep(.milliseconds(500))
            guard !Task.isCancelled, let self else { return }
            let ids = self.pendingCases.union(self.onScreen.keys)
            self.pendingCases = []
            if self.listSelection != nil {
                await self.refresh()
            } else if self.summary != nil {
                // Only Home's card has read: its summary follows the change too.
                await self.loadSummary()
            }
            for id in ids where self.details[id] != nil || self.onScreen[id] != nil {
                await self.refreshCase(id)
            }
        }
    }

    @ObservationIgnored private var pendingCases: Set<String> = []

    /// Waits for a pending ``changed(caseIDs:)`` refresh (tests).
    func settle() async {
        await refreshTask?.value
    }

    /// Sign-out: drops everything held in memory.
    public func reset() {
        refreshTask?.cancel()
        cases = [:]
        listIDs = []
        nextAfter = nil
        listState = .idle
        listUpdatedAt = nil
        listIsCached = false
        listSelection = nil
        listKeyLoaded = nil
        shownSummary = nil
        details = [:]
        detailStates = [:]
        gone = []
    }
}

/// A summary with the selection it was asked for.
private struct SelectedSummary: Sendable {
    var selection: SpaceSelection
    var value: ReturnsSummary
    var fetchedAt: Date

    func matches(_ current: SpaceSelection) -> SelectedSummary? {
        selection == current ? self : nil
    }
}
