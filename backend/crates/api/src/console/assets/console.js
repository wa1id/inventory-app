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
