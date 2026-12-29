// 「画面へ戻る」: the screens open the handbook in a tab of its own, so going to "/" there left the screen one came from in
// the other tab and opened the home page in this one. A tab with no page before this one is closed
// instead, which shows the screen again; where the browser does not let a page close its tab, the link goes to "/" as before.
document.addEventListener("click", event => {
  const link = event.target instanceof Element ? event.target.closest("a.to-app") : null;
  if (!link || history.length > 1) return;
  window.close();
});
