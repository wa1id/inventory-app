/**
 * Native-only copy for Thuis, area returns: cases, money, drop-off, refunds, print, shops, reminders, returns problems
 * (native-ios/docs/thuis/README.md, "Strings"). Everything goes under the one top-level group
 * `returns`, so `returns.x.y` becomes `L10n.Returns.X.y`; the Dutch is in
 * locales/nl.ts under the same group, between this area's markers. Owner: returns.
 * The admin console's returns pages (backend/modules/returns/src/console/strings.rs) are the
 * reference for the English.
 */
import { plural } from '@/i18n/format';

export const strings = {
  returns: {
    /** The Returns tab's title when the server has not sent one. */
    tabTitle: 'Returns',
    /** The locale the returns screens write days in ("Fri 12 Dec"): the language of the copy. */
    dateLocale: 'en_GB',

    /** The Returns tab: the money on top, then the list of returns. */
    list: {
      /** The screen's title. */
      title: 'Returns',
      /** The "+" button's spoken name. */
      add: 'Add a return',
      /** "+" menu: a new return from the label the shop sent (the import flow). */
      importLabel: 'Import a label',
      /** "+" menu: a new return typed in, without a label file. */
      withoutLabel: 'Without a label',
      /** The filter's spoken name. */
      filter: 'Show',
      /** The list's filters, as the console's. */
      filters: {
        open: 'Open',
        late: 'Late',
        done: 'Done',
        all: 'All',
      },
      /** No returns at all (filter Open or All). */
      emptyTitle: 'No returns yet',
      /** Under the empty title, for someone who may add returns. */
      emptyHint: 'Share a return label to Thuis or tap +.',
      /** Under the empty title, for someone who may only look. */
      emptyHintViewer: 'Returns added in your spaces show up here.',
      /** Filter Open with returns elsewhere. */
      noOpen: 'No open returns',
      /** Filter Late, nothing late. */
      noLate: 'Nothing is late',
      /** Under "Nothing is late". */
      noLateHint: 'Every refund still has time.',
      /** Filter Done, nothing done. */
      noDone: 'Nothing done yet',
      /** The list could not be loaded and nothing is on the phone. */
      loadFailed: 'The returns could not be loaded.',
      /** The next page could not be loaded: the button under the list. */
      loadMoreFailed: 'More returns could not be loaded. Tap to try again.',
      /** Shown offline over data from the phone: when it was loaded ("Last updated 5 minutes ago"). */
      lastUpdated: (when: string) => `Last updated ${when}`,
      /** Over the list while a file is dragged onto it. */
      dropHere: 'Drop the label here',
      /** A return with no shop. */
      noShop: 'No shop yet',
      /** A return whose amount is not known. */
      amountUnknown: 'Amount not known',
      /** After deleting a return, with an Undo button. */
      deleted: 'The return is deleted.',
      /** The button that brings a deleted return back. */
      undo: 'Undo',
    },

    /** The money summary over the list (returns_summary_get). */
    summary: {
      /** The card's title. */
      title: 'Money waiting',
      /** No open returns. */
      nothingWaiting: 'Nothing is waiting.',
      /** Under the amount: how many returns it comes from. */
      fromReturns: (count: number) => `from ${plural(count, 'return', 'returns')}`,
      /** Under the amount when no open return has an amount. */
      noAmountYet: (count: number) =>
        count === 1 ? '1 return has no amount yet' : `${count} returns have no amount yet`,
      /** Under the amount when some returns have an amount and some do not. */
      fromReturnsAndNoAmount: (count: number, without: number) =>
        `from ${plural(count, 'return', 'returns')} · ${without} more ${without === 1 ? 'has' : 'have'} no amount yet`,
      /** How much of the money is late, and on how many returns. */
      lateMoney: (amount: string, count: number) =>
        count === 1 ? `${amount} of it is late, on 1 return.` : `${amount} of it is late, on ${count} returns.`,
      /** Parcels still to take to the post. */
      toDropOff: (count: number) => `${plural(count, 'parcel', 'parcels')} to drop off.`,
      /** Of those, how many must go within two days. */
      dropOffSoon: (count: number) =>
        count === 1 ? '1 of them must go within two days.' : `${count} of them must go within two days.`,
      /** The earliest drop-off day ("The first by tomorrow."). */
      firstDropOff: (day: string) => `The first by ${day}.`,
      /** The Home card's line: "€84.50 waiting in 3 returns". */
      waitingIn: (amount: string, count: number) => `${amount} waiting in ${plural(count, 'return', 'returns')}`,
      /** The Home card when nothing has an amount yet. */
      openReturns: (count: number) => `${plural(count, 'open return', 'open returns')}`,
      /** The Home card's button to the tab. */
      show: 'Show returns',
    },

    /** A return's status in words, as the console's. */
    status: {
      imported: 'Not printed yet',
      printed: 'Printed',
      droppedOff: 'Dropped off',
      partlyRefunded: 'Partly refunded',
      disputed: 'Disputed',
      refunded: 'Refunded',
      cancelled: 'Cancelled',
      /** Next to the status when the refund is late. */
      refundLate: 'Refund late',
    },

    /** The next date of a return, in the list and on its screen. */
    due: {
      /** The refund is late. */
      daysLate: (count: number) => (count === 1 ? 'Refund 1 day late' : `Refund ${count} days late`),
      /** The refund's due day ("Refund due Mon 5 Jan"). */
      refundDue: (day: string) => `Refund due ${day}`,
      /** The drop-off deadline ("Drop off by Fri 12 Dec"). */
      dropOffBy: (day: string) => `Drop off by ${day}`,
      /** The drop-off deadline has passed. */
      dropOffPassed: (day: string) => `Drop-off day passed (${day})`,
      /** When the money came back. */
      refunded: (day: string) => `Refunded ${day}`,
      /** When the return was cancelled. */
      cancelled: (day: string) => `Cancelled ${day}`,
    },

    /** Days near today, inside the sentences above. */
    days: {
      today: 'today',
      tomorrow: 'tomorrow',
      yesterday: 'yesterday',
    },

    /** One return's screen. */
    detail: {
      /** Who handles the return, under its title. */
      handledBy: (name: string) => `handled by ${name}`,
      /** The return was not found (deleted, or no longer shared with you). */
      gone: 'This return is no longer here.',
      /** The return could not be loaded and is not on the phone. */
      loadFailed: 'This return could not be loaded.',
      /** The "more" menu's spoken name. */
      more: 'More',
      /** "More" menu: change the details. */
      edit: 'Edit details',
      /** "More" menu: delete the return. */
      delete: 'Delete return',
      /** The delete question. */
      deleteTitle: 'Delete this return?',
      /** Under the delete question. */
      deleteText: 'It goes from every list. You can undo it right after.',
      /** The details card. */
      details: 'Details',
      /** The space a return is in. */
      space: 'Space',
      /** The tracking link. */
      trackParcel: 'Track the parcel',
      /** The money card. */
      money: 'Money',
      /** What the shop should pay back. */
      expected: 'Expected back',
      /** What came back so far. */
      received: 'Received',
      /** What is still to come. */
      stillWaiting: 'Still waiting',
      /** When the refund is due (today or later), and how it is counted. */
      refundDueLine: (day: string, days: number) =>
        `The refund is due ${day} (${days} days after the return was asked for, or the drop-off day if that is later).`,
      /** The same once the day has passed and the money has not come. */
      refundWasDueLine: (day: string, days: number) =>
        `The refund was due ${day} (${days} days after the return was asked for, or the drop-off day if that is later).`,
      /** Before the drop-off: how the due day will be counted. */
      refundDueAfterDropOff: (days: number) =>
        `The refund is due ${days} days after the return was asked for, counted once the parcel is dropped off.`,
    },

    /** The case's fields, on its screen and in Edit. */
    fields: {
      title: 'Name',
      shop: 'Shop',
      order: 'Order number',
      tracking: 'Tracking number',
      carrier: 'Carrier',
      expected: 'Amount expected back',
      requestedOn: 'Return asked for on',
      dropOffBy: 'Drop off by',
      refundDays: 'Refund within (days)',
      droppedOffOn: 'Dropped off on',
      refundedOn: 'Last money received on',
      notes: 'Notes',
    },

    /** Carriers by the server's key. */
    carriers: {
      none: 'Not known',
      other: 'Another carrier',
      bpost: 'bpost',
      postnl: 'PostNL',
      dhl: 'DHL',
      dpd: 'DPD',
      gls: 'GLS',
      ups: 'UPS',
      fedex: 'FedEx',
    },

    /** The label on a return's screen. */
    label: {
      /** The card's title. */
      title: 'Label',
      /** The preview's spoken name. */
      previewA11y: 'The label exactly as it prints',
      /** No label yet. */
      none: 'No label yet',
      /** Under "No label yet". */
      noneHint: 'Add the label the shop sent.',
      /** Opens the crop editor for the label. */
      edit: 'Edit label',
      /** Imports another file as this return's label. */
      addNew: 'Add a new label',
      /** The preview could not be loaded. */
      previewFailed: 'The label can’t be shown right now.',
    },

    /** Printing a return's label (the case screen and the import flow). */
    print: {
      print: 'Print',
      printAgain: 'Print again',
      sendAgain: 'Send again',
      /** The print went to the printer. */
      sent: 'Sent to the printer.',
      /** The "recently printed" question when it came out. */
      againPrintedTitle: 'Print again?',
      /** The "recently printed" question when it has not come out yet. */
      againSentTitle: 'Send it again?',
      /** It came out less than a minute ago. */
      printedJustNow: 'This label was printed less than a minute ago. Print it again?',
      /** It came out some minutes ago. */
      printedMinutesAgo: (count: number) =>
        count === 1
          ? 'This label was printed 1 minute ago. Print it again?'
          : `This label was printed ${count} minutes ago. Print it again?`,
      /** Sent less than a minute ago, not out yet. */
      sentJustNow: 'This label was sent to the printer less than a minute ago and hasn’t come out yet. Send it again?',
      /** Sent some minutes ago, not out yet. */
      sentMinutesAgo: (count: number) =>
        count === 1
          ? 'This label was sent to the printer 1 minute ago and hasn’t come out yet. Send it again?'
          : `This label was sent to the printer ${count} minutes ago and hasn’t come out yet. Send it again?`,
      /** The printer is not ready, under Print and after sending. */
      computerOff: 'The printer’s computer is off. It will print when it’s back.',
      printerOff: 'The printer is off. It will print when it’s turned on.',
      notSetUp: 'No label printer is set up yet.',
      /** Why a closed return has no Print button. */
      closed: 'This return is closed, so its label isn’t printed any more.',
      /** The last print, on the return's screen. */
      lastPrint: 'Last print',
      /** A print's state in words. */
      states: {
        submitting: 'Sending to the printer',
        queued: 'Waiting for the printer',
        sent: 'Printing',
        printed: 'Printed',
        failed: 'Didn’t print',
        expired: 'Didn’t print: the printer was off.',
        cancelled: 'Cancelled',
      },
    },

    /** What can happen next, on a return's screen: the buttons ReturnsCase.actions lists. */
    actions: {
      /** The card's title. */
      title: 'What happened next',
      /** No actions (closed for good, or the person may only look). */
      nothing: 'Nothing more to do for this return.',
      dropOff: 'Dropped off',
      refund: 'Money received',
      dispute: 'Dispute',
      cancel: 'Cancel return',
      reopen: 'Reopen',
      /** Saves an action's form. */
      save: 'Save',
      /** Leaves an action's form. */
      close: 'Cancel',
    },

    /** Marking the parcel as dropped off. */
    dropOff: {
      title: 'Dropped off',
      text: 'The day you handed the parcel in. Add a photo of the receipt if you have one.',
      day: 'Day',
      receipt: 'Receipt (optional)',
      receiptHint: 'A photo or a PDF.',
      done: 'Marked as dropped off.',
    },

    /** Noting money that came back. */
    refund: {
      title: 'Money received',
      text: 'How much the shop paid back, and when. Part payments add up.',
      amount: 'Amount',
      day: 'Day',
      /** Under the amount: what is still waiting ("€59.95 still waiting"). */
      waitingHint: (amount: string) => `${amount} still waiting`,
      done: 'The money is noted.',
    },

    /** Disputing the refund. */
    dispute: {
      title: 'Dispute the refund',
      text: 'When the shop won’t pay, or pays too little. Reminders stop until you mark money as received.',
      note: 'Note (optional)',
      confirm: 'Dispute',
      done: 'Marked as disputed.',
    },

    /** Cancelling the return. */
    cancel: {
      title: 'Cancel this return?',
      text: 'For when you keep the item after all. You can reopen it later.',
      note: 'Note (optional)',
      confirm: 'Cancel return',
      keep: 'Keep it open',
      done: 'The return is cancelled. You can reopen it below.',
    },

    /** Reopening a cancelled or refunded return. */
    reopen: {
      done: 'The return is open again.',
    },

    /** The drop-off receipt. */
    receipt: {
      title: 'Drop-off receipt',
      open: 'Open the receipt',
      remove: 'Remove',
      removeTitle: 'Remove the receipt?',
      removeText: 'The receipt is taken off this return.',
      add: 'Add a receipt',
      none: 'No receipt added.',
      added: 'The receipt is added.',
      removed: 'The receipt is removed.',
      /** Where the receipt comes from. */
      camera: 'Take a photo',
      photos: 'Choose a photo',
      files: 'Choose a file',
      /** A chosen receipt, before saving. */
      chosen: 'Receipt added. It is sent when you save.',
      /** Takes a chosen receipt off the form. */
      discard: 'Remove the receipt',
      /** The receipt could not be opened. */
      openFailed: 'The receipt can’t be opened right now.',
      /** The file name of a receipt photo (no extension). */
      photoFileName: 'Receipt',
      /** The chosen file can't be a receipt (not a photo or PDF, or too large). */
      unusable: 'This file can’t be a receipt. Use a photo or a PDF of up to 20 MB.',
    },

    /** The return's history. */
    timeline: {
      title: 'What happened',
      /** Who did it: Thuis itself (reminders, the printer). */
      system: 'Thuis',
      /** Who did it: a person Thuis no longer knows. */
      someone: 'Someone',
      imported: 'Uploaded the label',
      created: 'Added the return',
      labelAdded: 'Added a new label',
      cropChanged: 'Moved the frame',
      printRequested: 'Sent the label to the printer',
      printed: 'The label came out of the printer',
      printFailed: 'The label didn’t print',
      droppedOff: (day: string) => `Dropped off the parcel (${day})`,
      refunded: (amount: string) => `Received ${amount}: all of it`,
      partlyRefunded: (amount: string) => `Received ${amount}`,
      disputed: 'Disputed the refund',
      cancelled: 'Cancelled the return',
      reopened: 'Reopened the return',
      edited: 'Changed the details',
      reminderDropOff: 'Reminded: drop off by tomorrow',
      reminderRefundDue: 'Reminded: the refund is due tomorrow',
      reminderRefundLate: 'Reminded: the refund is late',
      reminder: 'Sent a reminder',
      /** More history than one page. */
      showMore: 'Show more',
    },

    /** Changing a return's details. */
    edit: {
      title: 'Edit details',
      save: 'Save',
      close: 'Cancel',
      saved: 'Saved.',
      /** Under the amount. */
      expectedHint: 'Like 59,95. Leave empty when you don’t know yet.',
      /** Under "Drop off by" while it follows the shop's days. */
      dropOffByFromShop: 'From the shop’s drop-off days: it moves when the shop or the day the return was asked for changes. Pick another day to keep one.',
      /** The switch that gives the return a drop-off day. */
      hasDropOffBy: 'Drop-off deadline',
      /** Under "Refund within (days)". */
      refundDaysHint: (days: number) => `Leave empty to use the shop’s: ${days} days after the return was asked for.`,
      /** Leaving with changes. */
      discardTitle: 'Discard your changes?',
      discard: 'Discard',
      keepEditing: 'Keep editing',
    },

    /** Checks on the phone before sending. */
    input: {
      amountInvalid: 'Type an amount like 59,95.',
      amountZero: 'Type an amount above zero.',
      daysInvalid: 'Use a number of days from 1 to 365.',
      titleEmpty: 'Give the return a name.',
    },

    /** A new return without a label file. */
    newCase: {
      title: 'New return',
      create: 'Add',
      close: 'Cancel',
      /** Where it goes, when there is a choice. */
      space: 'Where does this return go?',
      /** Under the space choice. */
      spaceHint: 'Thuis remembers your choice for the next return.',
      /** A personal space in the choice. */
      personal: 'Only you',
      /** A shared space in the choice. */
      shared: 'Shared',
    },

    /** Shops and their saved label positions (Account > Shops). */
    shops: {
      title: 'Shops',
      lead: 'How long each shop takes to pay back, and the label positions Thuis remembers.',
      /** The account row. */
      accountRow: 'Shops',
      refundWithin: 'Refund within',
      dropOffWithin: 'Drop off within',
      /** After a number of days. */
      daysSuffix: 'days',
      /** An empty refund field. */
      usualDays: (days: number) => `Empty: the usual ${days} days.`,
      /** An empty drop-off field. */
      noDropOffLimit: 'Empty: no drop-off day.',
      hint: 'Days count from the day the return was asked for. A change moves the due days of open returns too, unless a return has its own.',
      none: 'No shops yet',
      noneHint: 'A shop is added when a return names it.',
      openReturns: (count: number) => plural(count, 'open return', 'open returns'),
      save: 'Save',
      saved: 'Saved.',
      loadFailed: 'The shops could not be loaded.',
      positions: 'Saved positions',
      positionsHint: 'Labels whose page matches open with the saved position.',
      noPositions: 'No saved positions',
      noPositionsHint: 'Turn on “Remember this position” when you place a label.',
      usedOnce: 'Used once',
      usedTwice: 'Used twice',
      usedTimes: (count: number) => `Used ${count} times`,
      notUsed: 'Not used yet',
      /** When it was last used ("last used 2 days ago"). */
      lastUsed: (when: string) => `last used ${when}`,
      /** A position's print size. */
      printSize: (percent: string) => `Print size ${percent} %`,
      pageA4: 'A4',
      pageLetter: 'Letter',
      pageA5: 'A5',
      pageA6: 'A6',
      pageLabel: '4 × 6 in',
      pageCm: (width: string, height: string) => `${width} × ${height} cm`,
      /** A page in landscape ("A4, sideways"). */
      sideways: (page: string) => `${page}, sideways`,
      delete: 'Delete',
      deleteTitle: (name: string) => `Delete “${name}”?`,
      deleteText: 'The next label from this shop opens with a suggested frame again.',
      deleted: 'The position is deleted.',
    },

    /** The texts for the server's returns.* and printing.* reasons. */
    problems: {
      titleInvalid: 'Give the return a name on one line.',
      nameInvalid: 'Give it a name on one line.',
      shopNameInvalid: 'Give the shop a name on one line.',
      tooLong: (max: string) => `That’s too long: at most ${max} characters.`,
      trackingInvalid: 'That isn’t a tracking number. Use letters and digits only.',
      currencyInvalid: 'That isn’t a currency code like EUR.',
      amountNegative: 'An amount can’t be below zero.',
      amountNotPositive: 'Type an amount above zero.',
      amountTooLarge: 'That amount is too large.',
      daysOutOfRange: (min: string, max: string) => `Use a number of days from ${min} to ${max}.`,
      dayInFuture: 'That day hasn’t come yet. Pick today or an earlier day.',
      setAndCleared: 'A field was both changed and emptied. Try again.',
      currencyFixed: 'Money already came back, so the currency stays as it is.',
      ownerInvalid: 'That person can’t handle returns in this space.',
      personalOwner: 'A return in a personal space is always handled by its owner.',
      ownerAdminOnly: 'Only the person who manages Thuis can hand a return to someone else.',
      notDroppedOff: 'The parcel hasn’t been dropped off, so there is no drop-off day to change.',
      notRefunded: 'No money came back yet, so there is no day to change.',
      listRestart: 'The list changed meanwhile. It is loaded again from the top.',
      receiptMissing: 'The receipt didn’t arrive. Add it again.',
      receiptOtherSpace: 'The receipt belongs to another space. Add it again.',
      receiptType: 'A receipt must be a photo or a PDF.',
      receiptInUse: 'That receipt is already used. Add a new photo of it.',
      shopExists: 'There is already a shop with that name.',
      shopChanged: 'The shop changed meanwhile. Try again.',
      templateNeedsShop: 'Add the shop to this return first, so the position can be remembered for it.',
      alreadyRefunded: 'This return is already refunded.',
      alreadyDroppedOff: 'This parcel is already dropped off.',
      alreadyDisputed: 'This refund is already disputed.',
      dropOffFirst: 'Drop the parcel off before disputing the refund.',
      cancelled: 'This return is cancelled. Reopen it first.',
      stillOpen: 'This return is still open.',
      notAllowed: 'That can’t be done with this return now.',
      notDeleted: 'This return isn’t deleted.',
      closed: 'This return is closed, so its label isn’t printed any more.',
      noLabel: 'Add a label first.',
      labelChanged: 'This return has another label now. Print it again to send that one.',
      printInProgress: 'The label is still on its way to the printer. Try again in a moment.',
      recentlyPrinted: 'This label was printed a moment ago.',
      copies: (min: string, max: string) => `Print ${min} to ${max} copies.`,
      printKey: 'The print request was incomplete. Try again.',
      printKeyReused: 'The print request got mixed up with another. Try again.',
      noPrinter: 'No label printer is set up yet.',
      notCancellableSent: 'This label already went to the printer.',
      notCancellablePrinted: 'This label already printed.',
      notCancellableFailed: 'This label didn’t print, so there is nothing to cancel.',
      notCancellableExpired: 'This label was not printed in time and will not print.',
      notCancellableCancelled: 'This label was already cancelled.',
      notCancellable: 'This print can’t be cancelled any more.',
    },
  },
};
