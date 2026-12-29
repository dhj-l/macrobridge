(function () {
  var el = document.getElementById("msg");
  if (el) {
    el.textContent = typeof window.__TOAST_TEXT__ === "string" ? window.__TOAST_TEXT__ : "";
  }
})();
