/**
 * Native-only copy for Thuis, area label editor: the label import, the share extension and the crop editor, their problems
 * (native-ios/docs/thuis/README.md, "Strings"). Everything goes under the one top-level group
 * `labelEditor`, so `labelEditor.x.y` becomes `L10n.LabelEditor.X.y`; the Dutch is in
 * locales/nl.ts under the same group, between this area's markers. Owner: label editor.
 * The admin console's editor (backend/modules/returns/src/console/strings.rs) is the reference
 * for the English.
 */
export const strings = {
  labelEditor: {
    /** The import flow's title (a new return from a label file). */
    title: 'Import a label',

    /** Where the label comes from, in the app (label-editor.md, "Import"). */
    sources: {
      /** The lead under the title. */
      lead: 'Add the return label the shop sent: a PDF, a screenshot or a photo of the paper label.',
      /** Files (the document picker). */
      files: 'Choose a file',
      /** Photos (the photo picker). */
      photos: 'Choose a photo',
      /** The camera, for a paper label. */
      camera: 'Take a photo',
      /** Under the system Paste button. */
      pasteHint: 'Copied a label in Mail? Paste it here.',
      /** The clipboard held nothing the import can use. */
      pasteNothing: 'There’s no PDF or picture to paste.',
      /** The file name of a photo taken with the camera (no extension). */
      photoFileName: 'Label photo',
      /** The file name of a pasted picture or PDF (no extension). */
      pastedFileName: 'Pasted label',
    },

    /** Choosing where the new return goes (core.md, "Where new things go"). */
    space: {
      /** The question over the list. */
      title: 'Where does this return go?',
      /** Under the list. */
      hint: 'Thuis remembers your choice for the next label.',
      /** Under a personal space's name. */
      personal: 'Only you',
      /** Under a shared space's name. */
      shared: 'Shared',
      /** No space where they may add returns: the import is not possible. */
      none: 'You can’t add returns. Ask the person who runs Thuis.',
    },

    /** Uploading the file. */
    upload: {
      /** While the file goes up and the server prepares it. */
      uploading: 'Uploading the label…',
      /** The same file was imported before (`already_imported`). */
      alreadyImported: 'This file was uploaded before. This is its return.',
      /** After a file problem: pick another file. */
      chooseAnother: 'Choose another file',
    },

    /** The crop editor (label-editor.md, "The editor"). */
    editor: {
      /** Its title. */
      title: 'Position the label',
      /** The lead over the page. */
      lead: 'Move the frame over the label. What is in the frame prints.',
      /** VoiceOver hint on the page. */
      help: 'Drag the frame to move it and pinch it to change its size. Move or zoom the page with two fingers outside the frame.',
      /** Snaps to the label found on this page. */
      fit: 'Fit',
      /** 100 %. */
      actualSize: 'Actual size',
      /** A quarter turn clockwise. */
      rotate: 'Rotate',
      /** Saves the frame and shows what prints. */
      next: 'Next',
      /** The scale, as the console shows it ("Print size 96 %"). */
      printSize: (percent: string) => `Print size ${percent} %`,
      /** VoiceOver label of the "−" beside the print size (the frame grows). */
      printSmaller: 'Print smaller',
      /** VoiceOver label of the "+" beside the print size (the frame shrinks). */
      printLarger: 'Print larger',
      /** The button over the page after zooming it: back to the whole page. */
      wholePage: 'Show the whole page',
      /** While the page picture loads. */
      loadingPage: 'Loading the page…',
      /** The page picture could not be loaded. */
      pageFailed: 'The page can’t be shown right now.',
      /** One page of several, in the page strip and for VoiceOver. */
      page: (page: string, pages: string) => `Page ${page} of ${pages}`,
      /** VoiceOver label of the page strip. */
      pages: 'Pages',
      /** Fit could not ask the server where the label is (busy, offline). */
      fitFallback: 'Couldn’t look at this page. The frame fills it.',
      /** After Fit, what it snapped to (the suggestion's `reason`). */
      fitReason: {
        labelOutline: 'The frame is on the label’s outline.',
        contentBounds: 'The frame is around what is printed on the page.',
        wholePage: 'The frame fills the page.',
      },
      /** VoiceOver label of the frame. */
      frame: 'Label frame',
      /** VoiceOver hint of the frame. */
      frameHint: 'Swipe up or down to change the print size. More actions move the frame.',
      /** VoiceOver actions that move the frame. */
      moveUp: 'Move up',
      moveDown: 'Move down',
      moveLeft: 'Move left',
      moveRight: 'Move right',
      /** While the frame is saved. */
      saving: 'Saving…',
      /** A 412: someone else changed the label meanwhile; the person's frame is kept. */
      changedElsewhere: 'This label changed on another device. Your frame is still here: tap Next to save it.',
      /** Leaving the editor with a frame that was not saved. */
      discardTitle: 'Leave without saving the frame?',
      /** The button that leaves. */
      discard: 'Leave',
      /** The button that stays. */
      keepEditing: 'Keep editing',
    },

    /** Warnings about the frame (render.md, "Warnings"). */
    warnings: {
      smaller: 'Smaller than actual size. The barcode may not scan.',
      lowResolution: 'The picture may print blurry.',
      extendsBeyondPage: 'Part of the frame is outside the page.',
      blank: 'This label is empty. Check the page and the frame.',
    },

    /** "Remember this position" (as the console's editor). */
    remember: {
      /** The switch when the shop has no saved position yet. */
      on: (shop: string) => `Remember this position for ${shop}`,
      /** The switch when the shop has one. */
      replace: (shop: string) => `Replace the saved position for ${shop}`,
      /** Under the switch. */
      hint: (shop: string) => `The next label from ${shop} opens here.`,
      /** Under the switch when the shop has a saved position. */
      saved: (shop: string) => `${shop} has a saved position for labels like this one.`,
      /** The return has no shop: no switch. */
      needsShop: 'Add the shop to this return to remember the position for its next label.',
    },

    /** The 1-bit preview after Next. */
    preview: {
      /** Its title. */
      title: 'Check the label',
      /** Under the picture. */
      lead: 'This is exactly what prints.',
      /** While it loads. */
      loading: 'Preparing the label…',
      /** It could not be loaded. */
      failed: 'The label can’t be shown right now.',
      /** VoiceOver label of the picture. */
      image: 'The label as it prints',
      /** Back to the editor. */
      change: 'Change the frame',
    },

    /** The print step (the print messages themselves are returns’). */
    print: {
      /** The button. */
      print: 'Print',
      /** While the print is sent. */
      sending: 'Sending…',
      /** Ends the flow. */
      done: 'Done',
    },

    /** The share extension (label-editor.md, "Share extension"). */
    share: {
      /** No session on this phone, or one of another server. */
      signIn: 'Open Thuis to sign in.',
      /** The server ended the session. */
      signInAgain: 'Open Thuis to sign in again.',
      /** Not exactly one PDF or picture was shared. */
      oneFile: 'Share one PDF or one picture of a return label.',
    },

    /** The server's reasons this area words (LabelEditorReasons.all). */
    problems: {
      fileEmpty: 'This file is empty.',
      fileNameInvalid: 'The file’s name can’t be read. Rename the file and try again.',
      uploadInterrupted: 'The file didn’t arrive in one piece. Try again.',
      fileTooLarge: 'This file is too large (at most 20 MB).',
      fileType: 'Thuis can’t use this file. Use a PDF or a picture of the label.',
      fileEncrypted: 'This PDF is protected with a password. Save a copy without one and try again.',
      fileUnreadable: 'This file can’t be opened. It may be damaged.',
      tooManyPages: (pages: string, max: string) => `This PDF has ${pages} pages; labels can have at most ${max}.`,
      pageTooLarge: 'This page or picture is too large to print.',
      noSuchPage: 'That page doesn’t exist.',
      frameInvalid: 'The frame can’t be printed like that. Press Fit and try again.',
      previewSize: 'The page can’t be shown at this size.',
      renderTimeout: 'This file took too long to prepare. Try again.',
      renderBusy: 'Many labels are being prepared right now. Try again in a minute.',
      renderUnavailable: 'This label can’t be opened right now. Try a picture of it, or try again later.',
    },
  },
};
