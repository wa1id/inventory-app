/**
 * Native-only copy for Thuis, area returns: cases, the refund, print, returns problems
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
      title: 'Returns',
      /** The "+" button's spoken name: it opens the label import. */
      add: 'Import a label',
      /** The filter's spoken name. */
      filter: 'Show',
      filters: {
        waiting: 'Waiting for a refund',
        all: 'All',
      },
      /** No returns at all (filter All). */
      emptyTitle: 'No returns yet',
      emptyHint: 'Share a return label to Thuis or tap +.',
      emptyHintViewer: 'Returns added in your spaces show up here.',
      /** Filter "Waiting for a refund" with nothing in it. */
      noWaiting: 'Nothing is waiting for a refund',
      noWaitingHint: 'Returns whose refund you marked as received are under All.',
      loadFailed: 'The returns could not be loaded.',
      loadMoreFailed: 'More returns could not be loaded. Tap to try again.',
      lastUpdated: (when: string) => `Last updated ${when}`,
      /** A row whose label has not come out of the printer yet. */
      notPrinted: 'Not printed yet',
      /** A row whose label printed ("Printed today", "Printed Fri 12 Dec"). */
      printedOn: (day: string) => `Printed ${day}`,
      /** Under a row's amount when the refund came. */
      received: 'Received',
      /** The summary when no waiting return has an amount. */
      amountUnknown: 'Amount not known',
      deleted: 'The return is deleted.',
      undo: 'Undo',
    },

    /** The money summary over the list and on Home (returns_summary_get). */
    summary: {
      title: 'Money waiting',
      nothingWaiting: 'Nothing is waiting.',
      fromReturns: (count: number) => `from ${plural(count, 'return', 'returns')}`,
      noAmountYet: (count: number) =>
        count === 1 ? '1 return has no amount yet' : `${count} returns have no amount yet`,
      fromReturnsAndNoAmount: (count: number, without: number) =>
        `from ${plural(count, 'return', 'returns')} · ${without} more ${without === 1 ? 'has' : 'have'} no amount yet`,
      /** The Home card's line: "€84.50 waiting in 3 returns". */
      waitingIn: (amount: string, count: number) => `${amount} waiting in ${plural(count, 'return', 'returns')}`,
      /** The Home card when no waiting return has an amount. */
      waitingReturns: (count: number) => `${plural(count, 'return', 'returns')} waiting for a refund`,
      show: 'Show returns',
    },

    /** Days near today, inside the sentences above. */
    days: {
      today: 'today',
      tomorrow: 'tomorrow',
      yesterday: 'yesterday',
    },

    /** One return's screen. */
    detail: {
      gone: 'This return is no longer here.',
      loadFailed: 'This return could not be loaded.',
      more: 'More',
      /** "More" menu: the note and the refund amount. */
      edit: 'Edit',
      delete: 'Delete return',
      deleteTitle: 'Delete this return?',
      deleteText: 'It goes from every list. You can undo it right after.',
    },

    /** The label on a return's screen. */
    label: {
      title: 'Label',
      previewA11y: 'The label exactly as it prints',
      none: 'No label yet',
      noneHint: 'Add the label the shop sent.',
      edit: 'Edit label',
      addNew: 'Add a new label',
      previewFailed: 'The label can’t be shown right now.',
    },

    /** Printing a return's label (the case screen and the import flow). */
    print: {
      print: 'Print',
      printAgain: 'Print again',
      sendAgain: 'Send again',
      sent: 'Sent to the printer.',
      againPrintedTitle: 'Print again?',
      againSentTitle: 'Send it again?',
      printedJustNow: 'This label was printed less than a minute ago. Print it again?',
      printedMinutesAgo: (count: number) =>
        count === 1
          ? 'This label was printed 1 minute ago. Print it again?'
          : `This label was printed ${count} minutes ago. Print it again?`,
      sentJustNow: 'This label was sent to the printer less than a minute ago and hasn’t come out yet. Send it again?',
      sentMinutesAgo: (count: number) =>
        count === 1
          ? 'This label was sent to the printer 1 minute ago and hasn’t come out yet. Send it again?'
          : `This label was sent to the printer ${count} minutes ago and hasn’t come out yet. Send it again?`,
      /** Under Print, and the question's text when Print is tapped anyway. A label waits 2 minutes. */
      computerOff: 'The printer’s computer is off. If it isn’t back within 2 minutes, the label won’t print.',
      printerOff: 'The printer is off. The label won’t print unless it’s on.',
      /** Print tapped while the printer or its computer is off. */
      offTitle: 'Print anyway?',
      printAnyway: 'Print anyway',
      notSetUp: 'No label printer is set up yet.',
      lastPrint: 'Last print',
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

    /** The refund on a return's screen. */
    refund: {
      title: 'Refund',
      amount: 'Refund amount',
      /** No amount filled in. */
      noAmount: 'Not filled in',
      markReceived: 'Mark refund as received',
      /** When the refund came ("Refund received on Friday 12 December"). */
      receivedOn: (day: string) => `Refund received on ${day}`,
      undo: 'Undo',
      /** The Undo button's spoken name. */
      undoA11y: 'Undo refund received',
      markedReceived: 'The refund is marked as received.',
      markedWaiting: 'The refund is waiting again.',
    },

    /** The note on a return's screen. */
    note: {
      title: 'Note',
      none: 'No note yet.',
      /** For someone who may edit, in place of "No note yet.". */
      add: 'Add a note',
    },

    /** Changing the note and the refund amount. */
    edit: {
      title: 'Edit return',
      note: 'Note',
      noteHint: 'What is in the parcel, so you know which return this is.',
      amount: 'Refund amount',
      amountHint: 'Like 59,95. Leave empty when you don’t know yet.',
      save: 'Save',
      close: 'Cancel',
      saved: 'Saved.',
      discardTitle: 'Discard your changes?',
      discard: 'Discard',
      keepEditing: 'Keep editing',
    },

    /** Checks on the phone before sending. */
    input: {
      amountInvalid: 'Type an amount like 59,95.',
    },

    /** The texts for the server's returns.* and printing.* reasons. */
    problems: {
      titleInvalid: 'Give the return a name on one line.',
      nameInvalid: 'Give it a name on one line.',
      tooLong: (max: string) => `That’s too long: at most ${max} characters.`,
      amountNegative: 'An amount can’t be below zero.',
      setAndCleared: 'A field was both changed and emptied. Try again.',
      listRestart: 'The list changed meanwhile. It is loaded again from the top.',
      notDeleted: 'This return isn’t deleted.',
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
