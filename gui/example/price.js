const SLICE = 9; // reais por fatia

function price(slices) {
  return slices * SLICE;
}

const slices = document.querySelector("#slices");
const total = document.querySelector("#total");

function show() {
  total.textContent = price(Number(slices.value)).toLocaleString("pt-BR", { style: "currency", currency: "BRL" });
}

slices.addEventListener("change", show);
show();
