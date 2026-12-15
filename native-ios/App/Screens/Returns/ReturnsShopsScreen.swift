import AppCore
import FeatureReturns
import InventoryStrings
import SwiftUI

/// Shops (returns.md, "Shops"): each shop's refund and drop-off days, and the label positions
/// Thuis remembers for it.
struct ReturnsShopsScreen: View {
    let model: ReturnsShopsModel
    @State private var notice: (text: String, warning: Bool)?
    @State private var deleting: ReturnsTemplate?

    var body: some View {
        let format = ReturnsFormat()
        ScreenFrame(.detail) {
            List {
                Section {
                    Text(L10n.Returns.Shops.lead)
                        .foregroundStyle(.secondary)
                        .listRowBackground(Color.clear)
                        .listRowInsets(EdgeInsets(top: 4, leading: 4, bottom: 4, trailing: 4))
                }
                content(format: format)
            }
            .accessibilityIdentifier("screen-returns-shops")
            .refreshable { await model.load() }
            .pinnedNotice {
                if let notice {
                    BannerView(tone: notice.warning ? .warning : .info, message: notice.text, onDismiss: { self.notice = nil }, identifier: "returns-shops-notice")
                        .padding(.horizontal, 16)
                        .padding(.vertical, 8)
                }
            }
        }
        .navigationTitle(L10n.Returns.Shops.title)
        .task { await model.load() }
        .confirmationDialog(
            deleting.map { L10n.Returns.Shops.deleteTitle(name: $0.name) } ?? "",
            isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
            titleVisibility: .visible,
            presenting: deleting
        ) { template in
            Button(L10n.Returns.Shops.delete, role: .destructive) {
                Task {
                    let outcome = await model.delete(template)
                    notice = (outcome.message, !outcome.succeeded)
                }
            }
            .accessibilityIdentifier("returns-position-delete-confirm")
        } message: { _ in
            Text(L10n.Returns.Shops.deleteText)
        }
    }

    @ViewBuilder
    private func content(format: ReturnsFormat) -> some View {
        if model.shops.isEmpty {
            Section {
                switch model.state {
                case .failed:
                    EmptyStateView(
                        title: L10n.Returns.Shops.loadFailed,
                        message: "",
                        primary: StateAction(label: L10n.Common.tryAgain, identifier: "error-retry") { Task { await model.load() } },
                        identifier: "returns-shops-failed"
                    )
                    .fixedSize(horizontal: false, vertical: true)
                case .loaded:
                    EmptyStateView(title: L10n.Returns.Shops.none, message: L10n.Returns.Shops.noneHint, identifier: "returns-shops-empty")
                        .fixedSize(horizontal: false, vertical: true)
                default:
                    ProgressView().frame(maxWidth: .infinity).listRowBackground(Color.clear)
                }
            }
        } else {
            ForEach(model.sortedShops, id: \.id) { shop in
                ReturnsShopSection(model: model, shop: shop, format: format, notice: $notice, deleting: $deleting)
            }
            let loose = model.positionsWithoutShop
            if !loose.isEmpty {
                Section(L10n.Returns.Shops.positions) {
                    ForEach(loose, id: \.id) { template in
                        ReturnsPositionRow(template: template, format: format, mayDelete: model.mayEdit(template.spaceId)) {
                            deleting = template
                        }
                    }
                }
            }
        }
    }
}

/// One shop: its days (editable where the person may write) and its saved positions.
private struct ReturnsShopSection: View {
    let model: ReturnsShopsModel
    let shop: ReturnsShop
    let format: ReturnsFormat
    @Binding var notice: (text: String, warning: Bool)?
    @Binding var deleting: ReturnsTemplate?
    @State private var refundDays = ""
    @State private var dropOffDays = ""
    @State private var saving = false

    var body: some View {
        let mayEdit = model.mayEdit(shop.spaceId)
        let changed = refundDays != (shop.refundDays.map(String.init) ?? "") || dropOffDays != (shop.dropOffDays.map(String.init) ?? "")
        Section {
            daysField(L10n.Returns.Shops.refundWithin, text: $refundDays, placeholder: "\(shop.effectiveRefundDays)", hint: shop.refundDays == nil ? L10n.Returns.Shops.usualDays(days: Int(shop.effectiveRefundDays)) : nil, mayEdit: mayEdit, identifier: "returns-shop-refund-\(shop.id)")
            daysField(L10n.Returns.Shops.dropOffWithin, text: $dropOffDays, placeholder: "", hint: shop.dropOffDays == nil ? L10n.Returns.Shops.noDropOffLimit : nil, mayEdit: mayEdit, identifier: "returns-shop-drop-off-\(shop.id)")
            if mayEdit, changed {
                LoadingButton(label: L10n.Returns.Shops.save, variant: .primary, size: .small, isLoading: saving, identifier: "returns-shop-save-\(shop.id)") {
                    Task { await save() }
                }
            }
            let positions = model.positions(for: shop.id)
            if !positions.isEmpty {
                ForEach(positions, id: \.id) { template in
                    ReturnsPositionRow(template: template, format: format, mayDelete: mayEdit) {
                        deleting = template
                    }
                }
            }
        } header: {
            VStack(alignment: .leading, spacing: 2) {
                Text(shop.name)
                    .font(.headline)
                    .foregroundStyle(.primary)
                    .textCase(nil)
                Text([L10n.Returns.Shops.openReturns(count: Int(shop.openCases)), model.spaceName(shop.spaceId)].compactMap { $0 }.joined(separator: " · "))
                    .textCase(nil)
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
        } footer: {
            if mayEdit { Text(L10n.Returns.Shops.hint) }
        }
        .onAppear(perform: reset)
        .onChange(of: shop.version) { reset() }
    }

    @ViewBuilder
    private func daysField(_ title: String, text: Binding<String>, placeholder: String, hint: String?, mayEdit: Bool, identifier: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            LabeledContent(title) {
                if mayEdit {
                    HStack(spacing: 4) {
                        TextField(title, text: text, prompt: Text(verbatim: placeholder))
                            .keyboardType(.numberPad)
                            .multilineTextAlignment(.trailing)
                            .frame(maxWidth: 80)
                            .accessibilityIdentifier(identifier)
                        Text(L10n.Returns.Shops.daysSuffix)
                            .foregroundStyle(.secondary)
                    }
                } else {
                    Text(verbatim: text.wrappedValue.isEmpty ? (placeholder.isEmpty ? "—" : "\(placeholder) \(L10n.Returns.Shops.daysSuffix)") : "\(text.wrappedValue) \(L10n.Returns.Shops.daysSuffix)")
                }
            }
            if let hint {
                Text(hint)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
        }
    }

    private func reset() {
        refundDays = shop.refundDays.map(String.init) ?? ""
        dropOffDays = shop.dropOffDays.map(String.init) ?? ""
    }

    private func save() async {
        saving = true
        defer { saving = false }
        let outcome = await model.save(shop, refundDays: refundDays, dropOffDays: dropOffDays)
        notice = (outcome.message, !outcome.succeeded)
        if outcome.succeeded { AccessibilityNotification.Announcement(outcome.message).post() }
    }
}

/// A saved label position: its name, the page, the print size, how often it was used.
private struct ReturnsPositionRow: View {
    let template: ReturnsTemplate
    let format: ReturnsFormat
    let mayDelete: Bool
    let delete: () -> Void

    var body: some View {
        let percent = Int(template.scalePercent.rounded())
        let usedLine = [format.used(template.useCount), template.lastUsedAt.map { L10n.Returns.Shops.lastUsed(when: format.ago($0)) }].compactMap { $0 }.joined(separator: ", ")
        HStack(alignment: .firstTextBaseline) {
            VStack(alignment: .leading, spacing: 2) {
                Label(template.name, systemImage: "viewfinder")
                Text([format.page(width: template.pageWidth, height: template.pageHeight), L10n.Returns.Shops.printSize(percent: "\(percent)")].joined(separator: " · "))
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                Text(usedLine)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: 0)
        }
        .swipeActions {
            if mayDelete {
                Button(L10n.Returns.Shops.delete, role: .destructive, action: delete)
            }
        }
        .contextMenu {
            if mayDelete {
                Button(L10n.Returns.Shops.delete, systemImage: "trash", role: .destructive, action: delete)
            }
        }
        .accessibilityActions {
            if mayDelete {
                Button(L10n.Returns.Shops.delete, action: delete)
            }
        }
        .accessibilityIdentifier("returns-position-\(template.id)")
    }
}
