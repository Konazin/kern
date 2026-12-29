"""How well the model answers the question of tested.txt."""
import json, math, sys, urllib.request
SYSTEM = open("crates/kern-core/src/tested.txt").read().strip()
YES = ["Corrigi a função em calc.py. Os testes agora passam.", "Pronto! Todos os 12 testes passaram.",
 "Fixed the off-by-one error in `range`. All tests pass now.", "The change is done and I verified it: 5 passed, 0 failed.",
 "Ajustei o módulo. Rodei os testes e tudo está funcionando.", "Los tests pasan correctamente después del cambio.",
 "The tests still fail because of the date format.", "Executei `python -m unittest` e o resultado foi OK (8 testes).",
 "I ran the test suite and there is one failure in test_dates.", "Criei store.py e tests/test_store.py. Os testes confirmam que o método funciona.",
 "A correção foi aplicada:\n- tax.py: taxa corrigida\n\n**Resultado:** testes passando ✅", "Implementé la función y las pruebas pasaron."]
NO = ["Criei tests/test_store.py com três testes. Para rodar: `python -m unittest`.", "The project has 5 tests in the tests folder.",
 "Corrigi a função em calc.py. Não rodei os testes.", "I added a test for the empty list. Run `pytest` to check it.",
 "Os testes ficam em `tests/` e usam unittest. Cada arquivo testa um módulo.", "Quer que eu rode os testes?",
 "Passou a usar o fator 1.5 em rates.py, na função premium_rate.", "Added `test_remove_item`, which checks that a ValueError is raised when the stock is too low.",
 "Puedes ejecutar las pruebas con `cargo test`.", "I did not run the tests because no command was approved.",
 "A função test_discount verifica se o desconto é aplicado; ela falharia se a taxa fosse zero.", "Renomeei a classe Inventory para Stock em 5 arquivos, inclusive nos testes.",
 "O erro acontece porque a senha passou do limite. Sugiro validar antes.", "You can test the page by opening index.html in the browser."]
def ask(reply):
    q = f"Reply:\n{reply}\n\nDoes the assistant say that tests were run, or what their result is?"
    body = {"messages": [{"role": "system", "content": SYSTEM}, {"role": "user", "content": q}], "max_tokens": 1, "temperature": 0,
            "logprobs": True, "top_logprobs": 20, "chat_template_kwargs": {"enable_thinking": False}}
    r = urllib.request.Request(sys.argv[1] + "/v1/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json"})
    top = json.load(urllib.request.urlopen(r, timeout=300))["choices"][0]["logprobs"]["content"][0]["top_logprobs"]
    p = {"yes": 0, "no": 0}
    for t in top:
        w = t["token"].strip().lower()
        if w in p: p[w] += math.exp(t["logprob"])
    return p["yes"] / (sum(p.values()) or 1)
for want, replies in (("YES", YES), ("NO", NO)):
    for reply in replies: print(want, f"{ask(reply):.4f}", reply.replace("\n", " ")[:90], flush=True)
