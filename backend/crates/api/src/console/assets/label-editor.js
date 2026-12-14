// The label frame editor: a fixed 4 x 6 frame over a page of the label
// file, like a photo crop tool. Served from /admin/assets under the CSP
// `script-src 'self'`; no inline code. Loaded only by the page that has
// an element with [data-label-editor].
//
// The frame stays put; the page moves under it. What is posted is the
// frame on the page in the label's own numbers (render.md, "Geometry"):
// page_index, x, y, width, height (points, origin top left, y down, on the
// unturned page) and rotation (0, 90, 180, 270: how far the framed part is
// turned clockwise to stand upright). Internally the frame is kept as its
// centre on the page, its short side and the rotation.
//
// * Drag the page (mouse, pen, one finger); two fingers pinch and move.
// * The wheel zooms about the pointer; + and - zoom about the centre.
// * Arrow keys move the page (Shift: further); + and - zoom; R turns.
// * Rotate: +90 degrees clockwise about the frame's centre, scale kept.
// * Fit: the label found on the page (the page's `fit`: frame and turn,
//   found when the file came in; for a page the import did not look at,
//   asked once of the page's `fit_src`), else the largest frame of the
//   current rotation inside the page, centred. Actual size: 100 % (a
//   short side of 288 points).
// * The percentage turns orange below the threshold the page gives
//   (90 % for PDFs, none for pictures).
(function () {
  "use strict";

  var LABEL_SHORT = 288; // the label's 4 in, in points
  var MIN_SHORT = 36; // 800 %
  var MAX_SHORT = 2880; // 10 %
  var ZOOM_STEP = 1.1;

  function init(root) {
    var pages = JSON.parse(root.getAttribute("data-pages") || "[]");
    var crop = JSON.parse(root.getAttribute("data-crop") || "{}");
    var words = JSON.parse(root.getAttribute("data-words") || "{}");
    var warnBelow = Number(root.getAttribute("data-warn-below") || "0");
    var blurAbove = Number(root.getAttribute("data-blur-above") || "0");
    var form = document.getElementById(root.getAttribute("data-form"));
    var stage = root.querySelector("[data-stage]");
    var canvas = root.querySelector("canvas");
    var scaleOut = root.querySelector("[data-scale]");
    var scaleNote = root.querySelector("[data-scale-note]");
    var pagePick = root.querySelector("[data-page]");
    if (!pages.length || !form || !stage || !canvas) {
      return;
    }
    var ctx = canvas.getContext("2d");
    var images = {};
    var hint = root.querySelector("[data-stage-hint]");

    var state = fromRect(crop);

    function fromRect(c) {
      var w = Number(c.width) || LABEL_SHORT;
      var h = Number(c.height) || LABEL_SHORT * 1.5;
      return {
        page: Math.min(Math.max(Number(c.page_index) || 0, 0), pages.length - 1),
        cx: (Number(c.x) || 0) + w / 2,
        cy: (Number(c.y) || 0) + h / 2,
        short: Math.min(w, h),
        rotation: ((Number(c.rotation) || 0) % 360 + 360) % 360,
      };
    }

    function sideways() {
      return state.rotation % 180 !== 0;
    }

    function rect() {
      var w = sideways() ? state.short * 1.5 : state.short;
      var h = sideways() ? state.short : state.short * 1.5;
      return { x: state.cx - w / 2, y: state.cy - h / 2, width: w, height: h };
    }

    function page() {
      return pages[state.page];
    }

    function clamp() {
      state.short = Math.min(Math.max(state.short, MIN_SHORT), MAX_SHORT);
      // The frame's centre stays on the page, so the frame always
      // overlaps it (the server refuses a frame entirely off the page).
      state.cx = Math.min(Math.max(state.cx, 0), page().w);
      state.cy = Math.min(Math.max(state.cy, 0), page().h);
    }

    // Screen geometry: the frame is a fixed upright 2:3 box in the middle
    // of the stage; `z` is screen pixels per page point.
    function view() {
      var width = canvas.clientWidth;
      var height = canvas.clientHeight;
      var frameH = Math.min(height * 0.88, width * 0.88 * 1.5);
      var frameW = frameH / 1.5;
      return {
        width: width,
        height: height,
        frameX: (width - frameW) / 2,
        frameY: (height - frameH) / 2,
        frameW: frameW,
        frameH: frameH,
        z: frameW / state.short,
      };
    }

    // A movement on screen as a movement on the page (the inverse of the
    // page's turn, then the zoom).
    function screenToPage(dx, dy, z) {
      var a = (-state.rotation * Math.PI) / 180;
      var cos = Math.round(Math.cos(a));
      var sin = Math.round(Math.sin(a));
      return { x: (dx * cos - dy * sin) / z, y: (dx * sin + dy * cos) / z };
    }

    function pan(dx, dy) {
      var d = screenToPage(dx, dy, view().z);
      state.cx -= d.x;
      state.cy -= d.y;
      changed();
    }

    // Zoom by `factor` (> 1: the page looks bigger, the frame takes less of
    // it) keeping the page point under screen point (sx, sy) in place.
    function zoom(factor, sx, sy) {
      var v = view();
      if (sx === undefined) {
        sx = v.frameX + v.frameW / 2;
        sy = v.frameY + v.frameH / 2;
      }
      var off = screenToPage(sx - (v.frameX + v.frameW / 2), sy - (v.frameY + v.frameH / 2), v.z);
      var anchorX = state.cx + off.x;
      var anchorY = state.cy + off.y;
      var before = state.short;
      state.short = Math.min(Math.max(state.short / factor, MIN_SHORT), MAX_SHORT);
      var ratio = state.short / before;
      state.cx = anchorX - off.x * ratio;
      state.cy = anchorY - off.y * ratio;
      changed();
    }

    function rotate() {
      state.rotation = (state.rotation + 90) % 360;
      changed();
    }

    function usable(f) {
      return !!f && Number(f.width) > 0 && Number(f.height) > 0;
    }

    // Asks the server where the label is on page `index` (once); then Fit
    // again if the person is still on that page and has not moved the page
    // or the frame meanwhile (the answer is kept for the Fit button).
    function askFit(index) {
      var p = pages[index];
      var seen = changes;
      p.asking = true;
      var request = { credentials: "same-origin", headers: { Accept: "application/json" } };
      var answer =
        typeof window.fetch === "function"
          ? window.fetch(p.fit_src, request).then(function (response) {
              return response.ok ? response.json() : null;
            })
          : Promise.resolve(null);
      answer
        .catch(function () {
          return null;
        })
        .then(function (found) {
          p.asking = false;
          p.asked = true;
          if (usable(found)) {
            p.fit = found;
          }
          if (state.page === index && changes === seen) {
            fit();
          }
        });
    }

    function wholePage() {
      var p = page();
      state.short = sideways() ? Math.min(p.w / 1.5, p.h) : Math.min(p.w, p.h / 1.5);
      state.cx = p.w / 2;
      state.cy = p.h / 2;
      changed();
    }

    function fit() {
      var p = page();
      if (usable(p.fit)) {
        var found = fromRect({
          page_index: state.page,
          x: p.fit.x,
          y: p.fit.y,
          width: p.fit.width,
          height: p.fit.height,
          rotation: p.fit.rotation,
        });
        state.cx = found.cx;
        state.cy = found.cy;
        state.short = found.short;
        state.rotation = found.rotation;
        changed();
        return;
      }
      if (p.fit_src && !p.asked) {
        // Its answer fits the frame (a few milliseconds of rendering).
        if (!p.asking) {
          askFit(state.page);
        }
        return;
      }
      wholePage();
    }

    function actualSize() {
      state.short = LABEL_SHORT;
      changed();
    }

    function percent() {
      return (LABEL_SHORT / state.short) * 100;
    }

    function round(n) {
      return String(Math.round(n * 1000) / 1000);
    }

    function writeForm() {
      var r = rect();
      form.elements.page_index.value = String(state.page);
      form.elements.x.value = round(r.x);
      form.elements.y.value = round(r.y);
      form.elements.width.value = round(r.width);
      form.elements.height.value = round(r.height);
      form.elements.rotation.value = String(state.rotation);
    }

    var lastNote = null;
    function writeScale() {
      var p = percent();
      if (scaleOut) {
        scaleOut.textContent = Math.round(p) + " %";
        var small = warnBelow > 0 && p < warnBelow - 0.05;
        var blurry = blurAbove > 0 && p > blurAbove + 0.05;
        scaleOut.classList.toggle("warn", small || blurry);
        var note = small ? words.smaller || "" : blurry ? words.blurry || "" : "";
        if (scaleNote && note !== lastNote) {
          scaleNote.textContent = note;
          lastNote = note;
        }
      }
    }

    var pending = false;
    var changes = 0;
    function changed() {
      changes += 1;
      clamp();
      writeForm();
      writeScale();
      if (!pending) {
        pending = true;
        window.requestAnimationFrame(function () {
          pending = false;
          draw();
        });
      }
    }

    function image(index) {
      if (!images[index]) {
        var img = new Image();
        img.decoding = "async";
        img.addEventListener("load", function () {
          if (index === state.page) {
            if (hint) {
              hint.hidden = true;
            }
            draw();
          }
        });
        img.addEventListener("error", function () {
          if (index === state.page && hint) {
            hint.textContent = words.failed || "";
            hint.hidden = false;
          }
        });
        img.src = pages[index].src;
        images[index] = img;
      }
      return images[index];
    }

    function draw() {
      var ratio = window.devicePixelRatio || 1;
      var w = Math.max(1, Math.round(canvas.clientWidth * ratio));
      var h = Math.max(1, Math.round(canvas.clientHeight * ratio));
      if (canvas.width !== w || canvas.height !== h) {
        canvas.width = w;
        canvas.height = h;
      }
      var v = view();
      var p = page();
      var img = image(state.page);
      ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
      ctx.fillStyle = "#3b3a37";
      ctx.fillRect(0, 0, v.width, v.height);
      // Outside the page prints white: the frame starts white.
      ctx.fillStyle = "#ffffff";
      ctx.fillRect(v.frameX, v.frameY, v.frameW, v.frameH);
      // The page, turned and zoomed so the framed part stands upright in
      // the frame.
      ctx.save();
      ctx.translate(v.frameX + v.frameW / 2, v.frameY + v.frameH / 2);
      ctx.rotate((state.rotation * Math.PI) / 180);
      ctx.scale(v.z, v.z);
      ctx.translate(-state.cx, -state.cy);
      ctx.fillStyle = "#ffffff";
      ctx.fillRect(0, 0, p.w, p.h);
      if (img.complete && img.naturalWidth > 0) {
        ctx.imageSmoothingEnabled = true;
        ctx.imageSmoothingQuality = "high";
        ctx.drawImage(img, 0, 0, p.w, p.h);
      }
      ctx.restore();
      // Everything outside the frame darkened.
      ctx.fillStyle = "rgba(20, 20, 18, 0.62)";
      ctx.beginPath();
      ctx.rect(0, 0, v.width, v.height);
      ctx.rect(v.frameX, v.frameY, v.frameW, v.frameH);
      ctx.fill("evenodd");
      ctx.lineWidth = 2;
      ctx.strokeStyle = "#e84700";
      ctx.strokeRect(v.frameX - 1, v.frameY - 1, v.frameW + 2, v.frameH + 2);
    }

    // Pointers: one drags, two pinch (and drag by their middle).
    var pointers = {};
    function count() {
      return Object.keys(pointers).length;
    }
    function pair() {
      var ids = Object.keys(pointers);
      var a = pointers[ids[0]];
      var b = pointers[ids[1]];
      return {
        x: (a.x + b.x) / 2,
        y: (a.y + b.y) / 2,
        d: Math.hypot(a.x - b.x, a.y - b.y),
      };
    }
    function local(event) {
      var box = canvas.getBoundingClientRect();
      return { x: event.clientX - box.left, y: event.clientY - box.top };
    }
    var last = null;
    canvas.addEventListener("pointerdown", function (event) {
      if (event.button !== undefined && event.button !== 0) {
        return;
      }
      try {
        canvas.setPointerCapture(event.pointerId);
      } catch (e) {
        // Not a pointer the browser tracks (synthetic): no capture.
      }
      pointers[event.pointerId] = local(event);
      last = count() >= 2 ? pair() : null;
      stage.classList.add("dragging");
      event.preventDefault();
    });
    canvas.addEventListener("pointermove", function (event) {
      var before = pointers[event.pointerId];
      if (!before) {
        return;
      }
      var now = local(event);
      if (count() >= 2) {
        pointers[event.pointerId] = now;
        var next = pair();
        if (last && last.d > 0 && next.d > 0) {
          zoom(next.d / last.d, next.x, next.y);
          pan(next.x - last.x, next.y - last.y);
        }
        last = next;
      } else {
        pointers[event.pointerId] = now;
        pan(now.x - before.x, now.y - before.y);
      }
      event.preventDefault();
    });
    function release(event) {
      delete pointers[event.pointerId];
      last = count() >= 2 ? pair() : null;
      if (count() === 0) {
        stage.classList.remove("dragging");
      }
    }
    canvas.addEventListener("pointerup", release);
    canvas.addEventListener("pointercancel", release);
    canvas.addEventListener(
      "wheel",
      function (event) {
        event.preventDefault();
        var at = local(event);
        var lines = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 400 : 1;
        var factor = Math.exp((-event.deltaY * lines) / 500);
        zoom(Math.min(Math.max(factor, 0.5), 2), at.x, at.y);
      },
      { passive: false }
    );

    stage.addEventListener("keydown", function (event) {
      var step = event.shiftKey ? 40 : 8;
      switch (event.key) {
        case "ArrowLeft":
          pan(-step, 0);
          break;
        case "ArrowRight":
          pan(step, 0);
          break;
        case "ArrowUp":
          pan(0, -step);
          break;
        case "ArrowDown":
          pan(0, step);
          break;
        case "+":
        case "=":
          zoom(ZOOM_STEP);
          break;
        case "-":
        case "_":
          zoom(1 / ZOOM_STEP);
          break;
        case "r":
        case "R":
          rotate();
          break;
        default:
          return;
      }
      event.preventDefault();
    });

    root.addEventListener("click", function (event) {
      var target = event.target instanceof Element ? event.target.closest("[data-action]") : null;
      if (!target) {
        return;
      }
      switch (target.getAttribute("data-action")) {
        case "rotate":
          rotate();
          break;
        case "fit":
          fit();
          break;
        case "actual":
          actualSize();
          break;
        case "zoom-in":
          zoom(ZOOM_STEP);
          break;
        case "zoom-out":
          zoom(1 / ZOOM_STEP);
          break;
        default:
          return;
      }
      event.preventDefault();
    });

    if (pagePick) {
      pagePick.addEventListener("change", function () {
        var index = Number(pagePick.value);
        if (index >= 0 && index < pages.length && index !== state.page) {
          state.page = index;
          if (hint) {
            hint.hidden = image(index).complete;
          }
          // The whole page at once; the label's place when it is known.
          if (!usable(pages[index].fit)) {
            wholePage();
          }
          fit();
        }
      });
    }

    if (typeof ResizeObserver === "function") {
      new ResizeObserver(function () {
        draw();
      }).observe(canvas);
    } else {
      window.addEventListener("resize", draw);
    }

    root.classList.add("ready");
    changed();
  }

  function start() {
    var roots = document.querySelectorAll("[data-label-editor]");
    for (var i = 0; i < roots.length; i++) {
      init(roots[i]);
    }
  }
  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", start);
  } else {
    start();
  }
})();
