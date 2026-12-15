/**
 * Native-only copy for Thuis, area inventory: the server sync, the import offer, inventory and recognition problems
 * (native-ios/docs/thuis/README.md, "Strings"). Everything goes under the one top-level group
 * `inventory`, so `inventory.x.y` becomes `L10n.Inventory.X.y`; the Dutch is in
 * locales/nl.ts under the same group, between this area's markers. Owner: inventory.
 */
import { plural } from '@/i18n/format';

export const strings = {
  inventory: {
    /** The Inventory tab's title when the server has not sent one. */
    tabTitle: 'Inventory',

    /** An edit refused because the phone is offline (cache-and-sync.md, "Offline"). */
    offline: {
      title: 'You’re offline',
      body: 'Needs internet. Try again when you’re online.',
    },

    /** Refusals the server sends without a reason, worded per operation (inventory.md, "Refusals"). */
    refused: {
      title: 'That didn’t work',
      dropZone: 'The drop zone can’t be changed.',
      tooManyPhotos: 'An item can have at most 20 photos.',
      restoreContainer: 'Restore the container first.',
      noSpace: 'You can’t add things to any space.',
      containerGone: 'This container was removed. Pick another one.',
    },

    /** Texts for the reasons inventory and recognition send. */
    problems: {
      keyReused: 'This item may have been added already.',
      syncRestart: 'Updating the inventory had to start again. Pull down to try again.',
      recognize: {
        notConfigured: 'Photo suggestions aren’t set up on this server.',
        busy: 'Photo suggestions are busy. Try again in a minute.',
        notWorking: 'Photo suggestions aren’t working right now.',
        timeout: 'The suggestion took too long. Try again.',
        tooMany: 'That’s a lot of suggestions in a short time. Try again later.',
        photoTooLarge: 'The photo is larger than 5 MB.',
        photoType: 'Send the photo as JPEG, PNG, WebP or GIF.',
        photoEmpty: 'The photo is empty.',
        photoCutOff: 'The photo didn’t arrive completely. Try again.',
        hintTooLong: 'The name can be at most 80 characters.',
      },
    },

    /** Items saved on this phone that the server doesn't have yet (cache-and-sync.md, "Drafts"). */
    drafts: {
      waiting: 'Waiting for internet',
      sending: 'Sending…',
      check: 'This item may have been added already.',
      refused: 'Not added',
      /** The Inventory tab's line while drafts wait. */
      count: (count: number) => plural(count, 'item waiting for internet', 'items waiting for internet'),
      /** Under `check` on the item's screen: what the person decides. */
      checkHint: 'If it’s in the list already, delete this one. If not, send it anyway.',
      /** Under the refusal's words on the item's screen. */
      refusedHint: 'Move it to another container, try again, or delete it.',
      /** Sends a `check` item with a new key (the server makes a new item). */
      sendAnyway: 'Send anyway',
      /** Sends a refused item again. */
      tryAgain: 'Try again',
      /** Add or Quick Snap when the person's folder on this phone could not be made. */
      unavailable: 'There’s no room on this phone to keep new items. Free up some space, then open Thuis again.',
    },

    /** The camera's words in Thuis, where item photos are on the server. */
    camera: {
      /** Before the camera permission prompt, for item photos. */
      captureBody: 'Photos of items are kept in Thuis for the people in this space, not in your photo library.',
      /** Camera access is off and there is nothing to type instead. */
      offBodySettings: 'Turn it on in Settings.',
      /** The camera did not start and there is nothing to type instead. */
      didNotStart: 'The camera did not start. Close and try again.',
    },

    /** Where a new item goes (Quick Snap and Add). */
    into: {
      label: (space: string) => `Into: ${space}`,
      title: 'Add new things to',
    },

    /** Where the inventory lives, under its counts on the inventory's first screen. */
    where: {
      thuis: 'In Thuis, with a copy on this phone',
      offline: 'Offline · showing what’s on this phone',
    },

    /** The inventory's sections, under the tab bar (they were build 18's tabs). */
    sections: {
      label: 'Inventory sections',
      addHint: 'Touch and hold for Quick Snap.',
      /**
       * The first section, the inventory's overview (build 18's Home tab). Not
       * "Home": Thuis's own Home tab sits in the tab bar right under it.
       */
      overview: 'Overview',
    },

    /** The sync's own line on the inventory's first screen. */
    sync: {
      failed: 'Couldn’t update the inventory. Showing what’s on this phone.',
      /** Inventory settings: when the last update from the server finished. */
      updated: 'Last updated',
    },

    /** Moving a location to another space. */
    moveSpace: {
      action: 'Move to another space',
      title: 'Move to which space?',
      done: (space: string) => `Moved to ${space}`,
    },

    /** The Account row that opens the inventory's own settings. */
    settingsRow: 'Inventory settings',

    /** "How it works" in Thuis (inventory.md, "Screens that change"): no joining, no phone on its own. */
    onboarding: {
      server: 'Your things are kept in Thuis, shared with the people in each space.',
      offline: 'This phone keeps a copy, so you can look things up without internet.',
      quickSnap: 'Quick Snap: take the photos now, add the details later.',
      labels: 'Print a label for a box. Scan it to see what is inside.',
    },

    /** Home's card of the newest items. */
    homeCard: {
      title: 'Recently added',
      empty: 'Nothing added yet',
      showAll: 'Show inventory',
    },

    /** The import offer and its report (migration.md). */
    importOffer: {
      title: 'Add what’s on this phone to Thuis',
      body: 'This phone still has the inventory from before Thuis. Add it so everyone in your household can find it.',
      accountRow: 'Add this phone’s inventory',
      /** The sheet's navigation title: short enough for an iPhone SE beside Not now. */
      screenTitle: 'This phone’s inventory',
      places: 'Locations',
      containers: 'Containers',
      items: 'Items',
      photos: 'Photos',
      space: 'Add to',
      pairedHome: 'This phone shared the household’s inventory, so it goes to Home.',
      add: 'Add to Thuis',
      notNow: 'Not now',
      adding: 'Adding…',
      tryAgain: 'Try again',
      failed: 'Not everything was added. Try again: nothing is added twice.',
      reportTitle: 'Added to Thuis',
      addedItems: (count: number) => `Added ${plural(count, 'item', 'items')}`,
      addedContainers: (count: number) => `Added ${plural(count, 'container', 'containers')}`,
      addedPlaces: (count: number) => `Added ${plural(count, 'location', 'locations')}`,
      unchanged: (count: number) => `${plural(count, 'thing was', 'things were')} already in Thuis`,
      shortCodes: (count: number) =>
        `${plural(count, 'container got a new label code', 'containers got new label codes')} because their codes were taken.`,
      newCode: (name: string, code: string) => `${name}: ${code}`,
      notAdded: (count: number) => `${plural(count, 'thing wasn’t', 'things weren’t')} added`,
      skipped: {
        elsewhere: 'Already in another space',
        deleted: 'Deleted in Thuis since',
        parentMissing: 'Its location or container is missing',
        invalid: 'Not valid',
        tokenInUse: 'Its label is used by another container',
        containerHasLabel: 'The container already has a label',
      },
      photosMissing: (count: number) =>
        count === 1
          ? '1 photo isn’t on this phone. It may be in your old backup: ask the person who runs Thuis to bring it over.'
          : `${count} photos aren’t on this phone. They may be in your old backup: ask the person who runs Thuis to bring them over.`,
      /** Photos whose file is empty, damaged or too large: left out, the rest went. */
      photosRefused: (count: number) =>
        count === 1
          ? '1 photo couldn’t be added: its file on this phone is damaged or too large.'
          : `${count} photos couldn’t be added: their files on this phone are damaged or too large.`,
      /** Build 18's database could not be read (locked, damaged). */
      unreadable: 'The inventory on this phone couldn’t be read. Nothing on it was changed. Try again now, or later from Account.',
      /** No space the person may add to (a paired phone without access to Home). */
      noSpace: 'There’s no space you may add to yet. Ask the person who runs Thuis to let you add things to Home, then try again.',
      done: 'Done',
    },
  },
};
