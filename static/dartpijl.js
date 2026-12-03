// Dartpijl: small progressive enhancements. Everything works without it;
// the server validates every form. Loaded from /static so the
// Content-Security-Policy can forbid inline scripts.
(function () {
  'use strict';

  // Mark the current tab; close the "Meer" menu on an outside tap.
  var path = location.pathname;
  document.querySelectorAll('.tabs > a').forEach(function (a) {
    var href = a.getAttribute('href');
    if (href === '/' ? path === '/' : path.indexOf(href) === 0) a.setAttribute('aria-current', 'page');
  });
  // Admin menu: mark the current page (the overview only on /admin itself).
  document.querySelectorAll('.admin-nav a').forEach(function (a) {
    var href = a.getAttribute('href');
    if (href === '/admin' ? path === '/admin' || path === '/admin/' : path.indexOf(href) === 0) a.setAttribute('aria-current', 'page');
  });
  var more = document.querySelector('.more');
  if (more) document.addEventListener('click', function (e) { if (!more.contains(e.target)) more.open = false; });

  // Buttons that ask first: <button data-confirm="Zeker weten?">.
  document.addEventListener('click', function (e) {
    var el = e.target.closest('[data-confirm]');
    if (el && !window.confirm(el.getAttribute('data-confirm'))) e.preventDefault();
  });

  // Read-only fields that select themselves (invite links).
  document.querySelectorAll('input[data-select]').forEach(function (input) {
    input.addEventListener('click', function () { input.select(); });
  });

  // Team page: counters per category and limits. The server validates anyway.
  var form = document.getElementById('team-form');
  if (form) {
    var max = parseInt(form.dataset.perCategory, 10);
    var update = function () {
      var total = 0;
      form.querySelectorAll('fieldset.category').forEach(function (fs) {
        var boxes = fs.querySelectorAll('input[name=player]');
        var checked = fs.querySelectorAll('input[name=player]:checked').length;
        total += checked;
        fs.querySelector('.count').textContent = checked;
        fs.classList.toggle('complete', checked === max);
        boxes.forEach(function (b) {
          if (!fs.disabled) b.disabled = !b.checked && checked >= max;
          var radio = b.closest('li').querySelector('input[name=captain]');
          if (!fs.disabled) radio.disabled = !b.checked;
          if (!b.checked) radio.checked = false;
        });
      });
      var label = document.getElementById('team-total');
      if (label) label.textContent = total + ' / ' + (max * 6) + ' spelers';
    };
    form.addEventListener('change', update);
    update();
  }
  // Predictions: one form for every open session. Mark unsaved changes and
  // warn before leaving; with one joker per round, a new joker replaces the
  // other open one in that round. The server checks the limit anyway.
  var predict = document.getElementById('predict-form');
  if (predict) {
    var dirty = false;
    var bar = predict.querySelector('.sticky-save');
    var state = predict.querySelector('.save-state');
    var perRound = parseInt(predict.dataset.jokersPerRound, 10);
    predict.addEventListener('change', function (e) {
      var box = e.target;
      if (box.name && box.name.charAt(0) === 'j' && box.checked && perRound === 1) {
        var round = box.closest('fieldset').dataset.round;
        predict.querySelectorAll('fieldset.match[data-round="' + round + '"]').forEach(function (fs) {
          var other = fs.querySelector('input[name^=j]');
          if (other && other !== box && other.checked && !fs.disabled) {
            other.checked = false;
            fs.classList.remove('has-joker');
          }
        });
      }
      if (box.name && box.name.charAt(0) === 'j') box.closest('fieldset').classList.toggle('has-joker', box.checked);
      if (!dirty) {
        dirty = true;
        if (bar) bar.classList.add('dirty');
        if (state) state.textContent = state.dataset.dirtyText;
      }
    });
    predict.addEventListener('submit', function () { dirty = false; });
    window.addEventListener('beforeunload', function (e) {
      if (dirty) { e.preventDefault(); e.returnValue = ''; }
    });
  }
})();
