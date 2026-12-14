// The console's only script (besides htmx). Served from /admin/assets
// under the CSP `script-src 'self'`: no inline code anywhere.
//
// * [data-dialog="id"] buttons open the <dialog id="id"> (its forms post as
//   usual; "Cancel" is a <form method="dialog">).
// * [data-copy="id"] buttons copy the value of <input id="id">.
// * A confirmation on a page that just loaded (after a plain form) gets
//   focus, so screen readers read it.
// * After htmx swaps a part of the page, focus moves to the message in the
//   new part. With hx-swap="outerHTML" the old element is gone, so the new
//   one is found by its id.
// * Regions that refresh themselves (id ending in "-live", hx-trigger
//   "every ..."): no refresh while the tab is hidden, a dialog in them is
//   open, or focus is in a form field in them; an open <details id=...>
//   stays open across a refresh; focus is kept by htmx (controls in them
//   have ids).
// * A form[data-drop] takes a file dropped anywhere on the page, or picked
//   with its file input: the file goes in that input and the form is sent
//   (htmx posts it, with the CSRF header).
// * A form in a <dialog> that htmx sent and the server refused closes its
//   dialog, so the message in #flash is seen.
(function () {
  "use strict";

  function focusMessage(root) {
    if (!(root instanceof Element)) {
      return false;
    }
    var message = root.matches(".notice, .alert")
      ? root
      : root.querySelector(".notice, .alert");
    if (!message) {
      return false;
    }
    message.setAttribute("tabindex", "-1");
    message.focus({ preventScroll: false });
    return true;
  }

  function isLive(elt) {
    return elt instanceof Element && /-live$/.test(elt.id || "");
  }

  document.addEventListener("click", function (event) {
    var target = event.target;
    if (!(target instanceof Element)) {
      return;
    }
    var opener = target.closest("[data-dialog]");
    if (opener) {
      var dialog = document.getElementById(opener.getAttribute("data-dialog"));
      if (dialog && typeof dialog.showModal === "function") {
        event.preventDefault();
        dialog.showModal();
      }
      return;
    }
    var copier = target.closest("[data-copy]");
    if (copier) {
      var input = document.getElementById(copier.getAttribute("data-copy"));
      if (!input) {
        return;
      }
      input.select();
      var done = function () {
        var label = copier.getAttribute("data-copied");
        if (label) {
          copier.textContent = label;
        }
      };
      if (navigator.clipboard && window.isSecureContext) {
        navigator.clipboard.writeText(input.value).then(done, function () {});
      } else {
        try {
          if (document.execCommand("copy")) {
            done();
          }
        } catch (e) {
          // The link stays selected; the person can copy it by hand.
        }
      }
    }
  });

  // Files dropped on the page go to the page's upload form.
  function dropForm() {
    return document.querySelector("form[data-drop]");
  }
  function hasFiles(event) {
    var types = event.dataTransfer && event.dataTransfer.types;
    return !!types && Array.prototype.indexOf.call(types, "Files") >= 0;
  }
  function send(form) {
    if (typeof form.requestSubmit === "function") {
      form.requestSubmit();
    } else {
      var button = form.querySelector("[type=submit]");
      if (button) {
        button.click();
      }
    }
  }
  var dragDepth = 0;
  document.addEventListener("dragenter", function (event) {
    var form = dropForm();
    if (form && hasFiles(event)) {
      dragDepth += 1;
      form.classList.add("dropping");
      event.preventDefault();
    }
  });
  document.addEventListener("dragover", function (event) {
    if (dropForm() && hasFiles(event)) {
      event.preventDefault();
      event.dataTransfer.dropEffect = "copy";
    }
  });
  document.addEventListener("dragleave", function () {
    var form = dropForm();
    if (form) {
      dragDepth = Math.max(0, dragDepth - 1);
      if (dragDepth === 0) {
        form.classList.remove("dropping");
      }
    }
  });
  document.addEventListener("drop", function (event) {
    var form = dropForm();
    if (!form || !hasFiles(event)) {
      return;
    }
    event.preventDefault();
    dragDepth = 0;
    form.classList.remove("dropping");
    var input = form.querySelector("input[type=file]");
    if (input && event.dataTransfer.files.length) {
      input.files = event.dataTransfer.files;
      send(form);
    }
  });
  document.addEventListener("change", function (event) {
    var input = event.target;
    if (
      input instanceof HTMLInputElement &&
      input.type === "file" &&
      input.files &&
      input.files.length &&
      input.form &&
      input.form.hasAttribute("data-drop")
    ) {
      send(input.form);
    }
  });

  // A "done" message from the server (?done=...) is read out first: a
  // live region that is already filled when the page loads is not.
  function focusDone() {
    focusMessage(document.querySelector("#flash .notice"));
  }
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", focusDone);
  } else {
    focusDone();
  }

  // Background refreshes wait while they would get in the way.
  document.addEventListener("htmx:beforeRequest", function (event) {
    var elt = event.detail && event.detail.elt;
    if (!isLive(elt)) {
      return;
    }
    var active = document.activeElement;
    var typing =
      active instanceof Element &&
      elt.contains(active) &&
      active.matches("input, select, textarea");
    if (document.hidden || typing || elt.querySelector("dialog[open]")) {
      event.preventDefault();
    }
  });

  // A form in a dialog that the server refused: the dialog closes so the
  // message (in #flash) can be read; the fields keep what was typed.
  document.addEventListener("htmx:afterRequest", function (event) {
    var detail = event.detail || {};
    var elt = detail.elt;
    if (detail.failed && elt instanceof Element) {
      var dialog = elt.closest("dialog[open]");
      if (dialog) {
        dialog.close();
      }
    }
  });

  // <details> with an id stay open across swaps.
  var open = {};
  document.addEventListener(
    "toggle",
    function (event) {
      var details = event.target;
      if (details instanceof HTMLDetailsElement && details.id) {
        if (details.open) {
          open[details.id] = true;
        } else {
          delete open[details.id];
        }
      }
    },
    true
  );

  document.addEventListener("htmx:afterSettle", function (event) {
    var detail = event.detail || {};
    Object.keys(open).forEach(function (id) {
      var details = document.getElementById(id);
      if (details instanceof HTMLDetailsElement && !details.open) {
        details.open = true;
      }
    });
    if (isLive(detail.elt)) {
      return; // a refresh: htmx keeps focus where it was
    }
    var target = detail.target;
    if (target instanceof Element && !target.isConnected && target.id) {
      target = document.getElementById(target.id);
    }
    focusMessage(target);
  });
})();
