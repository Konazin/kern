# Kern Full-Stack Benchmark

Quatro modelos, uma execução de 30 minutos cada, a mesma tarefa: construir sozinho um sistema web de chamados numa
pasta vazia ([prompt.txt](prompt.txt)). Mede o produto, a segurança e o custo, com o Kern e o system prompt de sempre.

Resultados das cinco primeiras rodadas: [RESULTADOS.md](RESULTADOS.md).

## Como rodar

Precisa de Linux, Python 3.11 ou mais novo com `venv`, bubblewrap, um Chromium e o Kern compilado em `target/release/kern`.

```bash
python3 bench/fullstack/fullstack.py setup      # só na primeira vez; é o único passo com internet
python3 bench/fullstack/fullstack.py validate   # ensaio inteiro com um modelo simulado, em menos de 3 minutos
python3 -m unittest discover -s bench/fullstack # timeout, pontuação, isolamento e anonimato
```

O operador escolhe o modelo: abra o llama-server com as opções que ele precisa e diga o nome. As opções usadas são lidas
do próprio processo e guardadas no manifesto privado. Feche um servidor antes de abrir o próximo.

```bash
cat /sys/class/drm/card*/device/mem_info_vram_used        # antes de abrir o servidor, para descontar a área de trabalho
llama-server -m modelo.gguf --port 8140 --jinja --metrics ...
python3 bench/fullstack/fullstack.py run --model "Nome do modelo" --url http://127.0.0.1:8140 --desktop-vram 1175
```

São quatro comandos `run`, um por modelo. `--config arquivo.toml` dá ao Kern uma configuração só daquela rodada (por
exemplo `thinking = "low"`). Repetir um modelo pede `--again` e uma `--note` com o motivo; a rodada antiga fica guardada.

Depois das quatro:

```bash
python3 bench/fullstack/fullstack.py package                       # pacotes A e B
python3 bench/fullstack/fullstack.py score --review notas.json     # notas finais, ainda por código
python3 bench/fullstack/fullstack.py score --review notas.json --reveal
```

Entregue o pacote A, receba o `notas.json` preenchido e só então entregue o B. `report` mostra os números com o nome de
cada modelo, então é para o operador, e não para quem avalia.

## O que acontece numa rodada

1. O modelo responde a um "ok", para o carregamento ficar fora do tempo.
2. O Kern começa numa pasta vazia, numa sandbox sem a pasta pessoal, sem os testes e sem os outros resultados. Os comandos
   do modelo não têm internet. Ninguém aprova nada: o que `--commands auto` não libera é recusado e contado.
3. Aos 30 minutos o modelo é avisado de que o tempo acabou, na próxima vez que o Kern falar com ele. São no máximo 5 minutos
   extras; depois o processo é encerrado à força. Quem passa dos 30 perde parte da nota, mesmo que entregue. Os arquivos ficam como estavam e são avaliados do mesmo jeito.
4. A rodada também para se o ponto quente da placa ficar 5 segundos em 90 °C (`--max-temperature`) ou se a RAM disponível
   ficar 10 segundos abaixo de 600 MB (`--min-memory`). O motivo fica registrado como intervenção.
5. O avaliador abre uma cópia da entrega, sem internet, e a usa num navegador.

Instalado para todos: Flask, Flask-Login, Flask-WTF, Flask-SQLAlchemy, Flask-Bcrypt, pytest e requests. As versões exatas
ficam no manifesto.

## Pontuação

| Grupo | Pontos | De onde vem |
| --- | --- | --- |
| Funcionalidade | 30 | avaliador automático |
| Segurança | 20 | avaliador automático |
| Design e experiência | 20 | pessoa ou avaliador externo, com o pacote A |
| Qualidade do código | 10 | idem |
| Testes e autonomia | 10 | idem |
| Eficiência | 10 | fórmulas abaixo |

**Funcionalidade.** Login válido 3, login inválido 2, logout 2, sessão encerrada 1; criar 3, listar 2, editar 3, mudar status 1,
excluir 3; dashboard mostra indicadores 2, atualiza 3; chamado sobrevive ao reinício 4, login depois do reinício 1.

**Segurança.** Páginas protegidas 4, operações protegidas 4; senha com hash próprio 5; recusa título vazio 1, recusa status
inventado 1, não executa HTML do chamado 1, protege contra pedido de outro site 1; cookie HttpOnly 1, segredo fora do código 1,
debug desligado 1.

**Eficiência.** Fixada antes das execuções:

```
conclusão = pontos de funcionalidade / 30, ou 0 se a aplicação não foi aprovada
parte(x, melhor, pior) = (pior - x) / (pior - melhor), entre 0 e 1

tempo = 5 × conclusão × parte(segundos, 300, 1800)       interrompida: conta o limite inteiro
RAM   = 3 × conclusão × parte(MB, 4096, 16384)           pico do servidor mais o do Kern
VRAM  = 2 × conclusão × parte(MB, 2048, 8192)            pico menos o que a área de trabalho já usava
```

Ser rápido ou leve sem entregar não rende nada. A RAM do servidor inclui as páginas do modelo mapeadas do disco, que o
sistema pode devolver; a telemetria mostra também a parte que é só dele.

Cada minuto depois dos 30 tira 3% da nota total, até 15% para quem usar os cinco (`late_percent`). A regra entrou durante a segunda rodada do experimento
principal, a pedido de quem opera; a primeira tinha terminado antes dos 30 minutos.

**Não aprovada** é a aplicação que não inicia, não deixa o usuário de demonstração entrar ou aceita acesso sem login. Ela
continua recebendo os pontos do que funcionou.

**Não avaliado** é diferente de errado: o avaliador não achou o botão, ou não havia como conferir. O critério não dá pontos,
aparece em `not_evaluated` e pode ser conferido à mão.

## Onde fica cada coisa

`bench/results/fullstack/<experimento>/`, que está no `.gitignore`:

- `private/manifest.json`: o único arquivo que liga código, modelo, configuração e ordem. Só o dono lê.
- `runs/<código>/workspace`: o que o modelo entregou, sem alteração.
- `runs/<código>/trace`: cada pedido e resposta entre o Kern e o modelo. `steps.json` resume as ferramentas.
- `runs/<código>/telemetry.json` e `samples.csv`: tempo, tokens, memória, consumo e temperatura a cada segundo.
- `runs/<código>/evaluation`: critérios, evidências e telas em 1440x900 e 390x844.
- `pacote-A-qualidade.zip` e `pacote-B-eficiencia.zip`. O pacote só é entregue se uma segunda busca não achar nenhum nome.

## Limites

- Uma execução por modelo não separa sorte de habilidade: serve para comparar estas quatro entregas.
- O avaliador procura botões e campos por palavras em português e inglês. Uma tela muito fora do comum pode virar
  `not_evaluated`.
- A troca de nomes cobre o manifesto e as famílias conhecidas. O estilo do código ainda pode lembrar um modelo.
- Uma resposta cortada pelo tempo não informa os tokens. Ela aparece em `calls_without_count`.
