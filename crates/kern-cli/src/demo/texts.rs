//! What the demo answers, in each language.

use crate::language::Language;

/// Texts of the demo in the current language.
pub fn d() -> &'static Texts {
    match Language::current() {
        Language::English => &ENGLISH,
        Language::Portuguese => &PORTUGUESE,
        Language::Spanish => &SPANISH,
    }
}

pub struct Texts {
    /// Folder of the main made-up project.
    pub project: &'static str,
    /// One more project for each star of git, after the calm sun of the main one.
    pub stars: [&'static str; 7],
    pub name: &'static str,
    pub details: fn(&str) -> String,
    pub examples: [(&'static str, &'static str); 3],
    pub hello: &'static str,
    pub help: &'static str,
    pub long: &'static str,
    pub slow: &'static str,
    /// What the model would think, when thinking is on.
    pub thought: &'static str,
    pub still_failing: &'static str,
    pub understood: fn(&str) -> String,
    pub refused: &'static str,
    pub planning: &'static str,
    pub will_look: &'static str,
    pub cause: &'static str,
    pub already_fixed: &'static str,
    pub fixed: &'static str,
    pub will_create: &'static str,
    pub created: &'static str,
    pub nothing_to_commit: &'static str,
    pub commit_message: &'static str,
    pub committed: &'static str,
    pub risky: &'static str,
    pub risky_done: &'static str,
    pub program_said: &'static str,
    pub weather_source: &'static str,
    pub forecast: fn(&str) -> String,
    pub weather_said: fn(&str) -> String,
}

static ENGLISH: Texts = Texts {
    project: "shop",
    stars: ["empty", "nebula", "flares", "giant", "pulsar", "eclipse", "supernova"],
    name: "Demo, no AI",
    details: |path| format!("Demo, with no model at all\nMade-up projects in {path}"),
    examples: [
        ("Fix the tax calculation", "The price was multiplied by 8 as if it were 800%. I fixed the formula."),
        ("Split the cart routes", "I moved the cart routes to a file of their own."),
        ("Tests for the discount coupon", "I wrote three tests: valid, expired and repeated coupon."),
    ],
    hello: "Hi! There is no AI here yet. Send `help` to see what you can try.",
    help: "\
There is no AI here, only ready answers. Everything else is real, on a made-up project. Send one of these words:

- `fix` reads the files, proposes an edit and runs the tests
- `create` proposes a new file
- `command` asks to run a program
- `install` asks for a risky command
- `commit` asks for a commit
- `weather` uses an outside tool, like a plugin's
- `long` answers with a big text, to scroll
- `slow` keeps thinking, to try Esc and the queue
- `error` pretends the model went down

Commands are on the `/` key, and `/effort` makes the demo think. A message that starts with `!`, like `!git log`, runs for real in the made-up project. The mouse scrolls, opens changes, clicks and selects text, which is copied as soon as you let go.

The `+` at the top opens another project in a tab. There is one for each state of the star of git.",
    long: "\
## A big text on purpose

Scroll with the **mouse** or with **PgUp** and **PgDn**. Esc goes back to the end. Long paragraphs like this one wrap by themselves at the width of the window, so try resizing the terminal while you look.

### List

- Short item
- Item long enough to go past the width of the column and continue on the line below, aligned with the start of the text and not with the bullet
- Item with `code` and **bold**

### Code

```python
def total(items):
    subtotal = sum(PRICES[item] for item in items)
    return apply_tax(subtotal)
```

### A little more

1. The black hole up there turns while the answer arrives and stops when it ends.
2. It grows as the conversation fills the context.
3. When something goes wrong it goes out. Send `error` to see.

That is all. The text ends here.",
    slow: "I thought hard and the answer is: hi.",
    thought: "The person wants something simple. I should look at the project first, and only then decide what to change. ",
    still_failing: "The tests still fail, as you can see above. With AI I would try again.",
    understood: |reason| format!("Got it: \"{reason}\". With AI I would redo it your way; here I stop."),
    refused: "All right, I did not touch anything.",
    planning: "You are in planning mode, so I only look. Shift+Tab goes back to editing.",
    will_look: "Let me look at the calculation and its test.",
    cause: "**RATE** is a percentage, but the formula uses the `8` directly and does not add the tax to the price.",
    already_fixed: "It is already fixed. Use `/undo` and ask me again to see it all once more.",
    fixed: "I fixed the formula in `tax.py`: it now adds 8% to the price. To go back, use `/undo`.",
    will_create: "I will put the discount coupon in its own file.",
    created: "Done, the coupon is in `coupon.py`.",
    nothing_to_commit: "There is nothing to commit yet. Send `fix` or `create` first.",
    commit_message: "Fix the final price",
    committed: "Committed.",
    risky: "Kern always highlights a request like this one. You can refuse it.",
    risky_done: "Do not worry, it was only `pip --version`: nothing was installed.",
    program_said: "The program answered:",
    weather_source: "example, no internet",
    forecast: |city| format!("{city}: 30 degrees, sunny"),
    weather_said: |text| format!("The tool answered: {text}. Made up, of course."),
};

static PORTUGUESE: Texts = Texts {
    project: "loja",
    stars: ["vazio", "nebulosa", "labareda", "gigante", "pulsar", "eclipse", "supernova"],
    name: "Demonstração, sem IA",
    details: |path| format!("Demonstração, sem modelo nenhum\nProjetos de mentira em {path}"),
    examples: [
        ("Corrigir cálculo do imposto", "O preço era multiplicado por 8, como se fosse 800%. Corrigi a fórmula."),
        ("Separar rotas do carrinho", "Separei as rotas do carrinho em um arquivo só para elas."),
        ("Testes do cupom de desconto", "Criei três testes: cupom válido, vencido e repetido."),
    ],
    hello: "Oi! Aqui eu ainda não tenho IA. Manda `ajuda` para ver o que dá para testar.",
    help: "\
Aqui não tem IA, só respostas prontas. O resto é de verdade, num projeto de mentira. Manda uma destas palavras:

- `corrige` lê os arquivos, propõe uma edição e roda os testes
- `cria` propõe um arquivo novo
- `comando` pede para rodar um programa
- `instala` pede um comando arriscado
- `commit` pede um commit
- `clima` usa uma ferramenta de fora, como as de um plugin
- `longa` responde com um texto grande, para rolar
- `demora` fica pensando, para testar o Esc e a fila
- `erro` finge que o modelo caiu

Os comandos ficam na tecla `/`, e `/pensar` faz a demo pensar. Mensagem que começa com `!`, como `!git log`, roda de verdade no projeto de mentira. O mouse rola, abre as mudanças, clica e seleciona texto, que é copiado assim que você solta.

O `+` lá em cima abre outro projeto em uma aba. Tem um para cada estado da estrela do git.",
    long: "\
## Um texto grande de propósito

Rola com o **mouse** ou com **PgUp** e **PgDn**. Esc volta para o final. Parágrafos compridos como este quebram sozinhos na largura da janela, então vale redimensionar o terminal enquanto olha.

### Lista

- Item curto
- Item comprido o bastante para passar da largura da coluna e continuar na linha de baixo, alinhado com o começo do texto e não com a bolinha
- Item com `código` e com **negrito**

### Código

```python
def total(items):
    subtotal = sum(PRICES[item] for item in items)
    return apply_tax(subtotal)
```

### Mais um pouco

1. O buraco negro lá em cima gira enquanto a resposta chega e para quando ela termina.
2. Ele cresce conforme a conversa ocupa o contexto.
3. No erro ele apaga. Manda `erro` para ver.

É isso. O texto acaba aqui.",
    slow: "Pensei bastante e a resposta é: oi.",
    thought: "A pessoa quer uma coisa simples. É melhor eu olhar o projeto primeiro, e só depois decidir o que mudar. ",
    still_failing: "Os testes ainda falham, como dá para ver aqui em cima. Com IA eu tentaria de novo.",
    understood: |reason| format!("Entendi: \"{reason}\". Com IA eu refaria do seu jeito; aqui eu paro."),
    refused: "Beleza, não mexi em nada.",
    planning: "Você está no modo de planejar, então eu só olho. Shift+Tab volta a editar.",
    will_look: "Vou olhar o cálculo e o teste.",
    cause: "**RATE** está em porcentagem, mas a conta usa o `8` direto e não soma o imposto ao preço.",
    already_fixed: "Já está corrigido. Usa `/desfazer` e me pede de novo para ver tudo outra vez.",
    fixed: "Corrigi a fórmula em `tax.py`: agora soma 8% ao preço. Para voltar atrás, usa `/desfazer`.",
    will_create: "Vou criar o cupom de desconto em um arquivo separado.",
    created: "Pronto, o cupom está em `coupon.py`.",
    nothing_to_commit: "Não tem nada para guardar ainda. Manda `corrige` ou `cria` antes.",
    commit_message: "Corrige o preço final",
    committed: "Commit feito.",
    risky: "Este é um pedido que o Kern sempre destaca. Pode recusar.",
    risky_done: "Fica tranquilo, era só um `pip --version`: não instalei nada.",
    program_said: "O programa respondeu:",
    weather_source: "exemplo, sem internet",
    forecast: |city| format!("{city}: 30 graus, sol"),
    weather_said: |text| format!("A ferramenta respondeu: {text}. É inventado, claro."),
};

static SPANISH: Texts = Texts {
    project: "tienda",
    stars: ["vacio", "nebulosa", "llamarada", "gigante", "pulsar", "eclipse", "supernova"],
    name: "Demostración, sin IA",
    details: |path| format!("Demostración, sin ningún modelo\nProyectos de mentira en {path}"),
    examples: [
        ("Corregir el cálculo del impuesto", "El precio se multiplicaba por 8, como si fuera 800%. Corregí la fórmula."),
        ("Separar las rutas del carrito", "Pasé las rutas del carrito a un archivo propio."),
        ("Pruebas del cupón de descuento", "Escribí tres pruebas: cupón válido, vencido y repetido."),
    ],
    hello: "¡Hola! Aquí todavía no hay IA. Envía `ayuda` para ver qué puedes probar.",
    help: "\
Aquí no hay IA, solo respuestas preparadas. Lo demás es real, en un proyecto de mentira. Envía una de estas palabras:

- `corrige` lee los archivos, propone una edición y ejecuta las pruebas
- `crea` propone un archivo nuevo
- `comando` pide ejecutar un programa
- `instala` pide un comando arriesgado
- `commit` pide un commit
- `clima` usa una herramienta externa, como las de un plugin
- `larga` responde con un texto grande, para desplazarse
- `tarda` se queda pensando, para probar Esc y la cola
- `error` finge que el modelo se cayó

Los comandos están en la tecla `/`, y `/pensar` hace pensar a la demo. Un mensaje que empieza con `!`, como `!git log`, se ejecuta de verdad en el proyecto inventado. El ratón desplaza, abre los cambios, pulsa y selecciona texto, que se copia en cuanto lo sueltas.

El `+` de arriba abre otro proyecto en una pestaña. Hay uno para cada estado de la estrella de git.",
    long: "\
## Un texto grande a propósito

Desplázate con el **ratón** o con **PgUp** y **PgDn**. Esc vuelve al final. Los párrafos largos como este se parten solos al ancho de la ventana, así que prueba a cambiar el tamaño de la terminal mientras miras.

### Lista

- Elemento corto
- Elemento lo bastante largo para pasar del ancho de la columna y seguir en la línea de abajo, alineado con el comienzo del texto y no con la viñeta
- Elemento con `código` y con **negrita**

### Código

```python
def total(items):
    subtotal = sum(PRICES[item] for item in items)
    return apply_tax(subtotal)
```

### Un poco más

1. El agujero negro de arriba gira mientras llega la respuesta y se detiene cuando termina.
2. Crece a medida que la conversación ocupa el contexto.
3. Con un error se apaga. Envía `error` para verlo.

Eso es todo. El texto acaba aquí.",
    slow: "Lo pensé mucho y la respuesta es: hola.",
    thought: "La persona quiere algo sencillo. Mejor miro primero el proyecto, y solo después decido qué cambiar. ",
    still_failing: "Las pruebas siguen fallando, como se ve aquí arriba. Con IA lo intentaría de nuevo.",
    understood: |reason| format!("Entendido: \"{reason}\". Con IA lo reharía a tu manera; aquí me detengo."),
    refused: "De acuerdo, no toqué nada.",
    planning: "Estás en el modo de planificar, así que solo miro. Shift+Tab vuelve a editar.",
    will_look: "Voy a mirar el cálculo y su prueba.",
    cause: "**RATE** es un porcentaje, pero la cuenta usa el `8` directamente y no suma el impuesto al precio.",
    already_fixed: "Ya está corregido. Usa `/deshacer` y pídemelo otra vez para verlo todo de nuevo.",
    fixed: "Corregí la fórmula en `tax.py`: ahora suma un 8% al precio. Para volver atrás, usa `/deshacer`.",
    will_create: "Voy a crear el cupón de descuento en un archivo aparte.",
    created: "Listo, el cupón está en `coupon.py`.",
    nothing_to_commit: "Todavía no hay nada que guardar. Envía `corrige` o `crea` antes.",
    commit_message: "Corrige el precio final",
    committed: "Commit hecho.",
    risky: "Kern siempre destaca un pedido como este. Puedes rechazarlo.",
    risky_done: "No te preocupes, solo era `pip --version`: no se instaló nada.",
    program_said: "El programa respondió:",
    weather_source: "ejemplo, sin internet",
    forecast: |city| format!("{city}: 30 grados, sol"),
    weather_said: |text| format!("La herramienta respondió: {text}. Es inventado, claro."),
};
