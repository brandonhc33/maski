/** La ventana es una app, no una página: sin menú del navegador ni imágenes o textos que se arrastran. */
export function preventBrowserGestures() {
  document.addEventListener("contextmenu", (event) => {
    // Donde se escribe, el menú sirve para cortar, copiar y pegar.
    if (!(event.target instanceof HTMLInputElement && event.target.type === "text")) event.preventDefault();
  });
  document.addEventListener("dragstart", (event) => event.preventDefault());
}
