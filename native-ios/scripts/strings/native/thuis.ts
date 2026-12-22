/**
 * Native-only copy for Thuis, area core: the shell, sign-in, account, spaces, problems by code, notifications
 * (native-ios/docs/thuis/README.md, "Strings"). Everything goes under the one top-level group
 * `thuis`, so `thuis.x.y` becomes `L10n.Thuis.X.y`; the Dutch is in
 * locales/nl.ts under the same group, between this area's markers. Owner: core.
 */
import { plural } from '@/i18n/format';

export const strings = {
  thuis: {
    /** The app's name, on the sign-in screen and in Account. */
    appName: 'Thuis',
    /** The caption under the mark while the app opens (after 400 ms). */
    opening: 'Opening Thuis…',
    /** The button that closes a message. */
    ok: 'OK',

    /** The sign-in screen (docs/thuis/sign-in.md, "First run"). */
    signIn: {
      /** One line under the name. */
      tagline: 'Your household’s things and returns, in one place.',
      /** The one button: opens the scanner. */
      button: 'Scan QR code',
      /** Under the button. */
      how: 'The person who runs Thuis can show you a QR code.',
      /** Shown to someone who used Voorraad on this phone (migration.md). */
      legacySafe: 'Your inventory on this phone is safe. You can add it to Thuis after signing in.',
      /** After a 401: the session ended (expired, signed out elsewhere, removed). */
      sessionEnded: 'You were signed out. Scan a new QR code to continue.',
      /** While the code is exchanged. */
      signingIn: 'Signing in…',
      /** A transport error during sign-in. */
      unreachable: 'Can’t reach Thuis. Check your connection.',
      /** A 429 on joining. */
      tooManyTries: 'Too many tries. Try again in a minute.',
      /** Why a scanned code did not sign this phone in. */
      failed: {
        codeInvalid: 'This QR code has expired or was already used. Ask for a new one.',
        other: 'Signing in didn’t work. Try again.',
      },
    },

    /** Inviting someone (Account > Invite someone) and scanning a Thuis code. */
    invite: {
      /** The page's title. */
      title: 'Invite someone',
      /** The name field's placeholder. */
      name: 'Name',
      /** Under the name field. */
      nameHint: 'What everyone in Thuis sees.',
      /** The access section's heading. */
      accessTitle: 'What they can use',
      /** The picker of a preset (Partner, Kid, House-sitter: the household's own names). */
      access: 'Access',
      /** In the access picker and in a space's picker. */
      noAccess: 'None',
      /** Under the access section. */
      accessHint: 'They also get a space of their own.',
      /** Makes the invite. */
      showCode: 'Show QR code',
      /** The heading over the people who are in already. */
      newPhoneTitle: 'New phone',
      /** Under those people. */
      newPhoneHint: 'For someone with a new phone, or who was signed out. Their other devices stay signed in.',
      /** VoiceOver hint on a person in that list. */
      newPhoneA11yHint: 'Shows a QR code for their phone',
      /** A person in that list who was invited and never came in. */
      notInYet: 'Not in Thuis yet',
      /** Over the QR code, for someone new. */
      scanThis: (name: string) => `Let ${name} scan this`,
      /** Over the QR code, for someone who is in already. */
      scanThisNewPhone: (name: string) => `Scan this with ${name}’s new phone`,
      /** Under the QR code. */
      scanHow: 'Open Thuis on their phone and tap Scan QR code. That is all.',
      /** Until when the code works. */
      worksUntil: (time: string) => `Works once, until ${time}.`,
      /** VoiceOver label of the QR code. */
      codeA11y: (name: string) => `QR code for ${name}`,
      /** The person scanned it. */
      joined: (name: string) => `${name} is in`,
      /** Leaves the page after that. */
      done: 'Done',
      /** The code expired or was replaced. */
      ended: 'This QR code no longer works',
      /** Makes another code for the same person. */
      newCode: 'New QR code',
      /** Making another code did not work. */
      codeFailed: 'That didn’t work. Try again.',
      /** Presets, spaces and people could not be loaded. */
      loadFailed: 'This couldn’t load.',
      /** The scanner's title pill. */
      scanTitle: 'Scan a Thuis code',
      /** Before the camera permission prompt, on the scanner. */
      cameraBody: 'Point it at the Thuis QR code.',
      /** A QR code that is nothing of this household's Thuis. */
      notAnInvite: 'This isn’t a Thuis code, or it belongs to another Thuis.',
      /** Someone else is signed in when an invite is opened. */
      switchTitle: 'Sign out first?',
      /** The body of that question. */
      switchBody: (name: string) => `${name} is signed in on this phone. To use this invite, ${name} is signed out first.`,
      /** Its confirm button. */
      switchConfirm: 'Sign out and continue',
    },

    /** The admin site's QR code on a computer, scanned with the admin's phone. */
    browserSignIn: {
      /** The question before signing the computer in. */
      title: 'Open the admin site there?',
      /** The body of that question. The name of a browser: Chrome on Mac. */
      body: (browser: string) => `This signs in ${browser} as you. Only continue if that is the screen you just scanned.`,
      /** Its confirm button. */
      approve: 'Sign in',
      /** It worked. */
      done: (browser: string) => `${browser} is signed in.`,
      /** The code expired, was used, or is not one. */
      gone: 'This QR code no longer works. Reload the page on your computer and scan the new one.',
      /** Someone who does not run Thuis scanned it. */
      adminOnly: 'Only the person who runs Thuis can open the admin site.',
      /** Scanned while signed out. */
      signInFirst: 'This QR code is for a computer. Sign in to Thuis on this phone first.',
    },

    /** The tab bar. Module tabs use each module's own title (inventory.tabTitle, returns.tabTitle). */
    tabs: {
      /** The overview tab. */
      home: 'Home',
    },

    /** Home: the overview with each module's card and the notifications. */
    home: {
      /** Home's navigation title. */
      title: 'Thuis',
      /** The notifications section's heading. */
      notifications: 'Notifications',
      /** No notifications at all. */
      noNotifications: 'Nothing new.',
      /** Marks every notification read. */
      markAllRead: 'Mark all as read',
      /** VoiceOver: an unread notification. */
      unread: 'Unread',
      /** The notifications could not be loaded. */
      notificationsFailed: 'Notifications couldn’t load.',
      /** VoiceOver label of the unread count on the Home tab. */
      unreadCount: (count: number) => plural(count, 'unread notification', 'unread notifications'),
    },

    /**
     * The app's own text for each notification kind (README "Notification kinds"), worded as in
     * backend/docs/contracts/README.md and the kernel's notices. `display` and the other
     * arguments are the notification's `loc_args`.
     */
    notifications: {
      printing: {
        jobPrinted: { title: 'Label printed', body: 'Your label is ready at the printer.' },
        jobExpired: { title: 'Not printed', body: 'The printer was off. Print again when it’s on.' },
        jobFailed: { title: 'The label didn’t print', body: 'Check the printer and try again.' },
      },
      identity: {
        personJoined: {
          title: (name: string) => `${name} joined Thuis`,
          body: 'They signed in for the first time.',
        },
      },
      system: {
        backupFailed: {
          title: 'Backup failed',
          /** `job` is one of `thuis.notifications.system.jobs`. */
          body: (job: string) => `The ${job} did not finish.`,
          /** The backup check's own wording. */
          bodyCheck: 'The backup check found a problem.',
          /** The restore test's own wording. */
          bodyRestoreTest: 'The weekly restore test did not pass.',
        },
        backupOverdue: {
          title: 'Backup overdue',
          body: (job: string, hours: string) => `No ${job} has finished in the last ${hours} hours.`,
        },
        backupRecovered: {
          title: 'Backups are working again',
          body: (job: string) => `The ${job} worked again.`,
        },
        storageLow: {
          title: 'Storage almost full',
          body: 'Less than 10% of the space for files is free.',
        },
        storageRecovered: {
          title: 'Storage is fine again',
          body: 'There is enough free space for files again.',
        },
        /** The backup jobs (`data.job`) in words. */
        jobs: {
          dump: 'database backup',
          predump: 'backup before the update',
          offsite: 'off-site backup',
          check: 'backup check',
          restoreTest: 'restore test',
          /** A job this build does not know. */
          other: 'backup',
        },
        /** Under a system notification, when it is opened. */
        details: 'Open the console on a computer for details.',
      },
      /** A kind this build has no words for, in Dutch (English shows the server's own text). */
      unknown: 'Something needs your attention',
    },

    /** The space switcher (core.md, "Space switcher"). */
    spaces: {
      /** The person's own space and every shared one: the default. */
      mySpaces: 'My spaces',
      /** Every space in the household (the admin only). */
      allSpaces: 'All spaces',
      /** Under All spaces. */
      allSpacesHint: 'Includes other people’s personal spaces.',
      /** After a space's name when the person may only look. */
      viewOnly: 'View only',
      /** VoiceOver label of the switcher. */
      switcher: 'Spaces',
      /** VoiceOver value of the switcher: what is shown now. */
      showing: (name: string) => `Showing ${name}`,
      /** A toast when the chosen space is no longer one of theirs. */
      gone: (name: string) => `${name} isn’t available any more. Showing My spaces.`,
    },

    /** The line at the top of every screen while offline (cache-and-sync.md, "Offline"). */
    offline: 'You’re offline. Showing what’s on this phone.',
    /** A write refused offline. */
    needsInternet: 'Needs internet. Try again when you’re online.',

    /** Account (core.md, "Account"). */
    account: {
      title: 'Account',
      /** VoiceOver label of the initials button in every toolbar. */
      button: (name: string) => `Account, ${name}`,
      /** The section with the person's spaces. */
      spaces: 'Spaces',
      /** The admin's line under their name. */
      admin: 'Runs Thuis',
      /** Roles in a space. */
      roles: {
        owner: 'Owner',
        editor: 'Can edit',
        viewer: 'View only',
      },
      /** Until a date (a membership that ends). */
      until: (date: string) => `Until ${date}`,
      sessions: 'Sessions',
      privacy: 'Privacy',
      oldBackupCode: 'Your old backup code',
      oldBackupCodeBody: 'Give this code to the person who runs Thuis to bring your old backup over.',
      copy: 'Copy',
      /** The admin's row that opens the invite page. */
      invite: 'Invite someone',
      /** Opens the scanner for an invite or the admin site's code. */
      scanCode: 'Scan a Thuis code',
      /** Under it, for the admin. */
      scanCodeAdminHint: 'Scan the code on your computer to open the admin site there.',
      /** Under it, for everyone else. */
      scanCodeHint: 'For a Thuis invite.',
      signOut: 'Sign out',
      signOutTitle: 'Sign out?',
      signOutBody: 'This phone’s copy is removed. Everything stays in Thuis.',
      /** Unsent items before signing out (the drafts question, cache-and-sync.md). */
      unsent: (count: number) =>
        `${plural(count, 'item hasn’t', 'items haven’t')} been sent yet. They stay on this phone and are sent when you sign in again.`,
      /** The app's version at the bottom. */
      version: (version: string) => `Thuis ${version}`,
    },

    /** Account > Sessions. */
    sessions: {
      title: 'Sessions',
      /** This phone's own session. */
      thisPhone: 'This phone',
      /** A session in a web browser (the console). */
      browser: 'Web browser',
      /** An app session without a device name. */
      app: 'Phone or tablet',
      /** When it was last used. */
      lastUsed: (when: string) => `Last used ${when}`,
      /** Signs out one other session. */
      signOut: 'Sign out',
      /** Confirm before signing out another session. */
      signOutTitle: (name: string) => `Sign out ${name}?`,
      signOutBody: 'It needs a new QR code to use Thuis again.',
      /** Under the list. */
      footer: 'Sign out this phone from Account.',
      loadFailed: 'Sessions couldn’t load.',
    },

    /** Account > Privacy: what Thuis keeps and where (core.md, "Account"). */
    privacy: {
      title: 'Privacy',
      intro: 'What Thuis keeps, and where.',
      homeTitle: 'Kept by your household',
      homeBody: 'Your household’s things, photos, return labels and amounts are stored on the household’s own Thuis server, which someone in your household runs.',
      phoneTitle: 'A copy on this phone',
      phoneBody: 'This phone keeps a copy so Thuis opens fast and works offline. The copy is removed when you sign out.',
      labelsTitle: 'Return labels',
      labelsBody: 'Return labels carry names and addresses. They stay on your household’s Thuis server.',
      photosTitle: 'Photo suggestions',
      photosBody: 'When you ask for a suggestion, the photo goes through your household’s Thuis server to the recognition service your household set up.',
      trackingTitle: 'No tracking',
      trackingBody: 'Nothing is used for advertising or tracking.',
    },

    /** Files opened in Thuis and links (core.md, "Routing"). */
    routing: {
      returnsOff: 'Return labels aren’t turned on for you. Ask the person who runs Thuis.',
    },

    /** Texts for a refusal without a reason this build knows, by its code (api-client.md, "Problems"). */
    problems: {
      unauthenticated: 'You were signed out. Scan a new QR code to continue.',
      forbidden: 'You can’t do this here.',
      notFound: 'This was removed.',
      conflict: 'This can’t be done right now.',
      preconditionFailed: 'This changed on another device. Here is the latest.',
      payloadTooLarge: 'This file is too big.',
      unsupportedMediaType: 'This kind of file can’t be used here.',
      invalid: 'Something here isn’t right. Check it and try again.',
      tooManyRequests: 'Too many tries. Try again in a minute.',
      unavailable: 'Thuis is not reachable right now.',
      /** 500, 428 (a bug), 405 and any code this build does not know. */
      internal: 'Something went wrong. Try again.',
    },
  },
};
