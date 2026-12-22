import AppCore
import InventoryStrings
import SwiftUI
import ThuisAPI

/// Account > Invite someone (sign-in.md, "Inviting"; the admin only): a name, what they may use,
/// then a QR code they scan with Thuis on their own phone. The same page makes a code for someone
/// who is in already and has a new phone.
struct InviteScreen: View {
    @Environment(ThuisContainer.self) private var container
    @Environment(SignedInScope.self) private var scope
    @State private var model: InviteModel?

    var body: some View {
        Group {
            if let model {
                if let invitation = model.invitation {
                    InviteCodeView(model: model, invitation: invitation)
                } else {
                    InviteForm(model: model, problemTexts: scope.problemTexts)
                }
            } else {
                ProgressView()
            }
        }
        .navigationTitle(L10n.Thuis.Invite.title)
        .navigationBarTitleDisplayMode(.inline)
        .task {
            let model = model ?? InviteModel(client: container.client, language: container.config.language)
            self.model = model
            await model.load()
        }
    }
}

private struct InviteForm: View {
    @Bindable var model: InviteModel
    let problemTexts: ProblemTexts
    @FocusState private var nameFocused: Bool

    var body: some View {
        List {
            if model.loadFailed {
                Section {
                    Label(L10n.Thuis.Invite.loadFailed, systemImage: "exclamationmark.triangle")
                        .foregroundStyle(.secondary)
                    Button(L10n.Common.tryAgain) { Task { await model.load() } }
                }
            }
            Section {
                TextField(L10n.Thuis.Invite.name, text: $model.name)
                    .textContentType(.name)
                    .textInputAutocapitalization(.words)
                    .autocorrectionDisabled()
                    .submitLabel(.done)
                    .focused($nameFocused)
                    .accessibilityIdentifier("invite-name")
            } footer: {
                Text(L10n.Thuis.Invite.nameHint)
            }
            Section {
                Picker(L10n.Thuis.Invite.access, selection: $model.presetID) {
                    ForEach(model.presets) { preset in
                        Text(verbatim: preset.name).tag(Optional(preset.id))
                    }
                    Text(L10n.Thuis.Invite.noAccess).tag(String?.none)
                }
                .accessibilityIdentifier("invite-access")
                ForEach($model.spaces) { $space in
                    Picker(selection: $space.role) {
                        Text(L10n.Thuis.Account.Roles.editor).tag(Optional(InviteModel.Role.editor))
                        Text(L10n.Thuis.Account.Roles.viewer).tag(Optional(InviteModel.Role.viewer))
                        Text(L10n.Thuis.Account.Roles.owner).tag(Optional(InviteModel.Role.owner))
                        Text(L10n.Thuis.Invite.noAccess).tag(InviteModel.Role?.none)
                    } label: {
                        Label(space.name, systemImage: "person.2")
                    }
                }
            } header: {
                Text(L10n.Thuis.Invite.accessTitle)
            } footer: {
                Text(L10n.Thuis.Invite.accessHint)
            }
            Section {
                Button {
                    nameFocused = false
                    Task { await model.inviteNewPerson() }
                } label: {
                    HStack(spacing: 8) {
                        Label(L10n.Thuis.Invite.showCode, systemImage: "qrcode")
                        if model.isCreating {
                            Spacer()
                            ProgressView()
                        }
                    }
                    // A list row's button keeps its colour when disabled.
                    .foregroundStyle(model.canCreate ? AnyShapeStyle(.tint) : AnyShapeStyle(.tertiary))
                }
                .disabled(!model.canCreate)
                .accessibilityIdentifier("invite-create")
            } footer: {
                if model.createFailed {
                    Text(model.problem.map { problemTexts.text(for: $0) } ?? L10n.Thuis.SignIn.unreachable)
                        .foregroundStyle(.red)
                        .accessibilityIdentifier("invite-problem")
                }
            }
            if !model.people.isEmpty {
                Section {
                    ForEach(model.people, id: \.id) { person in
                        Button {
                            nameFocused = false
                            Task { await model.newPhone(for: person) }
                        } label: {
                            HStack(spacing: 12) {
                                Initials(name: person.displayName, size: 30)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(person.displayName).foregroundStyle(.primary)
                                    if person.status == .invited {
                                        Text(L10n.Thuis.Invite.notInYet)
                                            .font(.footnote)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                                Spacer()
                                Image(systemName: "qrcode")
                                    .foregroundStyle(.secondary)
                                    .accessibilityHidden(true)
                            }
                        }
                        .disabled(model.isCreating)
                        .accessibilityHint(L10n.Thuis.Invite.newPhoneA11yHint)
                        .accessibilityIdentifier("invite-person-\(person.id)")
                    }
                } header: {
                    Text(L10n.Thuis.Invite.newPhoneTitle)
                } footer: {
                    Text(L10n.Thuis.Invite.newPhoneHint)
                }
            }
        }
        .overlay {
            if model.isLoading, model.presets.isEmpty { ProgressView() }
        }
        .accessibilityIdentifier("invite-form")
    }
}

/// The QR code, until its person is in or it ends.
private struct InviteCodeView: View {
    let model: InviteModel
    let invitation: InviteModel.Invitation
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ScrollView {
            VStack(spacing: 24) {
                switch invitation.state {
                case .open: codeToScan
                case .joined: personIsIn
                case .ended: codeEnded
                }
            }
            .padding(24)
            .frame(maxWidth: 480)
            .frame(maxWidth: .infinity)
        }
        .scrollBounceBehavior(.basedOnSize)
        .task(id: invitation.id) { await model.watch() }
        .sensoryFeedback(.success, trigger: invitation.state == .joined) { _, joined in joined }
        .accessibilityIdentifier("invite-code")
    }

    @ViewBuilder private var codeToScan: some View {
        Text(invitation.isNewPerson
            ? L10n.Thuis.Invite.scanThis(name: invitation.name)
            : L10n.Thuis.Invite.scanThisNewPhone(name: invitation.name))
            .font(.title3.weight(.semibold))
            .multilineTextAlignment(.center)
            .accessibilityAddTraits(.isHeader)
        // Black on white in dark mode too: cameras need the contrast.
        ViewThatFits(in: .horizontal) {
            QrCodeImage(payload: invitation.url, side: 280, quietZone: 20)
            QrCodeImage(payload: invitation.url, side: 220, quietZone: 16)
        }
        .clipShape(.rect(cornerRadius: 20))
        .overlay { RoundedRectangle(cornerRadius: 20).strokeBorder(Color(.separator), lineWidth: 0.5) }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(L10n.Thuis.Invite.codeA11y(name: invitation.name))
        .accessibilityAddTraits(.isImage)
        .accessibilityIdentifier("invite-qr")
        VStack(spacing: 8) {
            Text(L10n.Thuis.Invite.scanHow)
            Text(L10n.Thuis.Invite.worksUntil(time: invitation.expiresAt.formatted(date: .omitted, time: .shortened)))
                .foregroundStyle(.secondary)
        }
        .font(.callout)
        .multilineTextAlignment(.center)
    }

    @ViewBuilder private var personIsIn: some View {
        Image(systemName: "checkmark.circle.fill")
            .font(.system(size: 64))
            .foregroundStyle(.green)
            .accessibilityHidden(true)
            .padding(.top, 40)
        Text(L10n.Thuis.Invite.joined(name: invitation.name))
            .font(.title2.weight(.semibold))
            .multilineTextAlignment(.center)
            .accessibilityIdentifier("invite-joined")
        Button(L10n.Thuis.Invite.done) {
            model.finish()
            dismiss()
        }
        .buttonStyle(.bordered)
        .controlSize(.large)
    }

    @ViewBuilder private var codeEnded: some View {
        Image(systemName: "clock.badge.xmark")
            .font(.system(size: 56))
            .foregroundStyle(.secondary)
            .accessibilityHidden(true)
            .padding(.top, 40)
        Text(L10n.Thuis.Invite.ended)
            .font(.title3.weight(.semibold))
            .multilineTextAlignment(.center)
        Button(L10n.Thuis.Invite.newCode) { Task { await model.renew() } }
            .buttonStyle(.bordered)
            .controlSize(.large)
            .disabled(model.isCreating)
            .accessibilityIdentifier("invite-new-code")
        if model.createFailed {
            Text(L10n.Thuis.Invite.codeFailed)
                .font(.callout)
                .foregroundStyle(.red)
        }
    }
}
