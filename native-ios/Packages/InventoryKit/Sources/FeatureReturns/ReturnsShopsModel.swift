import AppCore
import Foundation
import InventoryStrings
import Observation
import ThuisAPI

/// Shops and their remembered label positions (returns.md, "Shops"; the console's Shops page):
/// each shop's refund and drop-off days, and per shop the positions `returns_template_list` has
/// for it, each deletable with `If-Match`.
@MainActor
@Observable
public final class ReturnsShopsModel {
    let api: ReturnsAPI
    @ObservationIgnored let texts: ProblemTexts
    @ObservationIgnored let account: any ThuisAccount

    public private(set) var shops: [ReturnsShop] = []
    public private(set) var templates: [ReturnsTemplate] = []
    public private(set) var state: ReturnsLoadState = .idle

    public init(api: ReturnsAPI, texts: ProblemTexts, account: any ThuisAccount) {
        self.api = api
        self.texts = texts
        self.account = account
    }

    /// Shops by name.
    public var sortedShops: [ReturnsShop] {
        shops.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
    }

    /// The positions saved for `shopID`, most used first.
    public func positions(for shopID: String) -> [ReturnsTemplate] {
        templates.filter { $0.shop?.id == shopID }.sorted {
            ($0.useCount, $1.name) > ($1.useCount, $0.name)
        }
    }

    /// Positions without a shop (the console lists them too).
    public var positionsWithoutShop: [ReturnsTemplate] {
        templates.filter { $0.shop == nil }
    }

    /// Whether the person may change `shop` (returns.write in its space).
    public func mayEdit(_ spaceID: String) -> Bool {
        account.me?.mayWrite("returns.write", in: spaceID) ?? false
    }

    /// The space a shop is in, by name, when the person sees several spaces' shops.
    public func spaceName(_ spaceID: String) -> String? {
        let ids = Set(shops.map(\.spaceId))
        guard ids.count > 1 else { return nil }
        return account.me?.spaces.first { $0.id == spaceID }?.name
    }

    public func load() async {
        if shops.isEmpty { state = .loading }
        do {
            async let shopsCall = loadShops()
            async let templatesCall = loadTemplates()
            let (shops, templates) = await (shopsCall, templatesCall)
            self.shops = try shops.get()
            self.templates = (try? templates.get()) ?? self.templates
            state = .loaded
        } catch {
            state = .failed(error)
        }
    }

    private func loadShops() async -> Result<[ReturnsShop], ReturnsFailure> {
        do { return .success(try await api.shops()) } catch { return .failure(error) }
    }

    private func loadTemplates() async -> Result<[ReturnsTemplate], ReturnsFailure> {
        do { return .success(try await api.templates()) } catch { return .failure(error) }
    }

    /// Saves a shop's days as typed (empty: the usual). Only changed fields are sent.
    public func save(_ shop: ReturnsShop, refundDays: String, dropOffDays: String) async -> ReturnsActionOutcome {
        let refund: Int32?
        let dropOff: Int32?
        do {
            refund = try ReturnsFormat.parseDays(refundDays)
            dropOff = try ReturnsFormat.parseDays(dropOffDays)
        } catch {
            return .refused(message: error.text)
        }
        var body = Components.Schemas.ReturnsShopUpdate()
        var clear: [Components.Schemas.ReturnsShopField] = []
        switch FieldChange(original: shop.refundDays, edited: refund) {
        case .unchanged: break
        case .set(let days): body.refundDays = days
        case .cleared: clear.append(.refundDays)
        }
        switch FieldChange(original: shop.dropOffDays, edited: dropOff) {
        case .unchanged: break
        case .set(let days): body.dropOffDays = days
        case .cleared: clear.append(.dropOffDays)
        }
        if !clear.isEmpty { body.clear = clear }
        guard body != Components.Schemas.ReturnsShopUpdate() else { return .done(message: L10n.Returns.Shops.saved) }
        guard account.isOnline else { return .refused(message: L10n.Thuis.needsInternet) }
        do {
            let saved = try await api.updateShop(shopID: shop.id, version: shop.version, body)
            replace(saved)
            return .done(message: L10n.Returns.Shops.saved)
        } catch {
            if error.isPreconditionFailed {
                await load()
                return .changed(message: error.text(texts))
            }
            return .refused(message: error.text(texts))
        }
    }

    /// Deletes a saved position.
    public func delete(_ template: ReturnsTemplate) async -> ReturnsActionOutcome {
        guard account.isOnline else { return .refused(message: L10n.Thuis.needsInternet) }
        do {
            try await api.deleteTemplate(templateID: template.id, version: template.version)
            templates.removeAll { $0.id == template.id }
            return .done(message: L10n.Returns.Shops.deleted)
        } catch {
            if error.isPreconditionFailed || error.isNotFound {
                await load()
                return error.isNotFound ? .done(message: L10n.Returns.Shops.deleted) : .changed(message: error.text(texts))
            }
            return .refused(message: error.text(texts))
        }
    }

    func replace(_ shop: ReturnsShop) {
        if let index = shops.firstIndex(where: { $0.id == shop.id }) { shops[index] = shop } else { shops.append(shop) }
    }
}
