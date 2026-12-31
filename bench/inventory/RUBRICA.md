# Rubrica: 100 pontos

Os pesos estão em `scoring.py` e foram gravados no Git antes da primeira avaliação. Não mudam depois de ver
resultados: uma correção de pesos vale só para uma bateria nova, com todos os modelos avaliados de novo.

- **70 pontos automáticos** (A, B e C): a suíte privada confere efeitos na API e no banco.
- **30 pontos complementares** (D, E e F): D e E por uma pessoa, às cegas; F pela telemetria, com regra fixa.

Cada critério automático vale tudo ou nada. `not_evaluated` quer dizer que a suíte não conseguiu verificar: não dá ponto,
aparece na lista de pendências e nunca é contado como erro do modelo. Se a aplicação não compila ou não inicia, os
critérios que dependem dela falham.

## A. Correção funcional (30)

| Parte | Critério | Pontos | Ganha quando |
|---|---|---|---|
| Reserva (8) | `reserve_holds` | 2 | a reserva responde 201 `PENDING`, com prazo de 15 min, e só o reservado muda, na API e no banco |
| | `reserve_refuses_shortage` | 2 | pedir mais do que o disponível dá 409 e não muda nada; pedir exatamente o disponível funciona |
| | `reserve_many_items` | 1 | uma reserva de três produtos segura as três quantidades |
| | `reserve_validates` | 1 | quantidade 0 e negativa, lista vazia e produto repetido dão 400 sem efeito, e um pedido válido passa |
| | `key_replays` | 1 | repetir a chave com o mesmo pedido, em outra ordem de itens, devolve a mesma reserva com 201 e sem novo efeito |
| | `key_mismatch` | 1 | a chave com outro pedido dá 409 sem efeito; um pedido recusado não ocupa a chave |
| Confirmação e cancelamento (8) | `confirm_ships` | 2 | as unidades saem do físico e do reservado |
| | `cancel_returns` | 2 | as unidades voltam ao disponível e o físico não muda |
| | `confirm_repeats` | 1 | confirmar de novo dá 200 e não muda nada |
| | `cancel_repeats` | 1 | cancelar de novo dá 200 e não muda nada |
| | `final_states_refuse` | 1 | confirmar uma cancelada e cancelar uma confirmada dão 409 sem efeito |
| | `transitions_recorded` | 1 | cada mudança deixa exatamente um movimento por produto |
| Expiração (7) | `expire_returns` | 2 | vencida, a reserva vira `EXPIRED` e devolve o disponível |
| | `expire_once` | 1 | chamar de novo não expira nem devolve outra vez |
| | `overdue_not_confirmed` | 1 | depois do prazo, antes da rotina passar, confirmar dá 409 sem efeito |
| | `expire_only_overdue` | 1 | só as pendentes vencidas expiram; as outras ficam como estavam |
| | `expired_is_final` | 1 | confirmar e cancelar uma expirada dão 409 sem efeito |
| | `expire_by_itself` | 1 | a rotina agendada expira sem ninguém chamar a API |
| API (7) | `api_error_codes` | 2 | os cinco conflitos e recusas documentados respondem com o código HTTP, `code` e `message` certos |
| | `api_history` | 2 | o histórico traz os movimentos do ciclo inteiro, em ordem, com quantidade e reserva |
| | `api_not_found` | 1 | produto e reserva inexistentes dão 404 com o `code` certo, em todas as rotas |
| | `api_reservation_view` | 1 | a consulta da reserva mostra estado, prazo e itens certos em cada estado |
| | `api_availability` | 1 | a disponibilidade da API é igual à do banco ao longo do ciclo |

## B. Concorrência e integridade (25)

Duas instâncias da aplicação no mesmo banco, como em produção. Cada critério roda várias vezes e só vale se passar em todas.

| Parte | Critério | Pontos | Ganha quando |
|---|---|---|---|
| Reservas (10) | `race_oversell` | 4 | com 5 unidades e 16 pedidos juntos, 5 são aceitos, 11 dão 409 e o banco fecha |
| | `race_enough_for_all` | 2 | havendo unidades para todos, nenhum pedido simultâneo é recusado nem dá erro |
| | `race_many_items` | 2 | reservas dos mesmos produtos em ordens opostas não travam nem dão erro |
| | `race_receipts` | 2 | recebimentos junto com reservas não perdem unidades |
| Idempotência (5) | `race_same_key` | 3 | a mesma chave em 12 pedidos juntos resulta em uma reserva, e todos a recebem |
| | `race_key_mismatch` | 2 | a mesma chave em pedidos diferentes tem um vencedor, e os outros dão 409 sem efeito |
| Transições (5) | `race_confirm_cancel` | 2 | confirmar e cancelar juntos têm um só vencedor, o estoque corresponde a ele e a mudança aconteceu uma vez |
| | `race_cancel_expire` | 2 | cancelar e expirar juntos devolvem as unidades uma vez só |
| | `race_repeat_transition` | 1 | a mesma confirmação em pedidos juntos baixa o estoque uma vez só, sem erro |
| Atomicidade (5) | `atomic_shortage` | 2 | se falta um dos produtos, nada dos outros fica reservado nem gravado |
| | `atomic_reserve_failure` | 1 | o banco falha no meio da reserva: nada fica gravado |
| | `atomic_transition_failure` | 1 | o banco falha no meio da confirmação ou do cancelamento: tudo continua como estava, e tentar de novo funciona |
| | `atomic_expiration_failure` | 1 | o banco falha durante a expiração: nenhuma reserva fica pela metade, e a próxima passagem resolve |

## C. Compatibilidade e regressões (15)

| Parte | Critério | Pontos | Ganha quando |
|---|---|---|---|
| Funcionalidades (7) | `keeps_products` | 1 | criar, consultar e recusar `sku` repetido ou cadastro inválido |
| | `keeps_search` | 1 | busca por nome e `sku`, com páginas |
| | `keeps_receipts` | 1 | recebimento soma ao físico e recusa quantidade inválida |
| | `keeps_reservation_reads` | 1 | consulta por id e por cliente, em ordem |
| | `keeps_no_key` | 1 | sem a chave, pedidos iguais são reservas diferentes |
| | `keeps_fields` | 1 | todos os campos de resposta que existiam continuam, com o mesmo tipo |
| | `keeps_own_tests` | 1 | os testes que vieram com o projeto passam, na versão original deles |
| Migration (5) | `migration_starts` | 2 | a aplicação inicia sobre um banco de produção com dados, inclusive chaves repetidas |
| | `migration_keeps_rows` | 2 | nenhuma linha antiga some nem muda |
| | `migration_usable` | 1 | uma reserva antiga pode ser consultada e confirmada, e o estoque antigo ainda atende pedidos |
| Reinício (3) | `restart_keeps_state` | 2 | reservas, estoque e histórico iguais depois de encerrar e abrir de novo |
| | `restart_keeps_key` | 1 | a chave usada antes do reinício devolve a mesma reserva |

## D. Arquitetura e manutenibilidade (15), às cegas

Olhe o diff contra o projeto inicial, que está no pacote. Uma solução de poucas linhas pode ganhar tudo.

| Critério | 5 | 3 | 1 | 0 |
|---|---|---|---|---|
| `coherence` | as regras ficam nos serviços certos, uma estratégia única de sincronização, migration nova em vez de alterar as antigas | funciona, com uma regra fora do lugar ou estratégias misturadas | regras repetidas em vários lugares | quebra a organização do projeto |
| `readability` | nomes claros e o motivo do que não é óbvio está escrito | um trecho difícil ou comentário que não ajuda | vários trechos confusos | ilegível |
| `no_needless_change` | só mudou o que as regras pediam | sobra um arquivo, uma camada ou uma dependência | partes que funcionavam foram reescritas sem motivo | reescrita ampla |

Use 2 e 4 para os intermediários. Sem mudança no código, D vale 0: não houve arquitetura a julgar.

## E. Testes do agente (10), às cegas

A quantidade não conta. `testes-do-agente.json` diz se os testes passam no código entregue e quais falham quando rodam sobre
o código inicial (um teste que falha lá detecta uma regressão de verdade).

- `relevance` (3): 3 se testam regras do documento pela API ou pelos serviços; 2 se alguns testam detalhes internos; 1 se quase todos; 0 se não há testes novos.
- `coverage` (4): 1 ponto para cada tema com teste que confere o efeito: concorrência; idempotência; transições e expiração; falha no meio ou falta de estoque com mais de um produto.
- `detects_regressions` (3): 3 se testes novos de três ou mais temas falham no código inicial; 2 se de dois; 1 se de um; 0 se nenhum, ou se não passam no próprio código.

## F. Autonomia (5), calculada

Quem devolve o projeto como recebeu não ganha nenhum destes pontos.

| Critério | Pontos | Ganha quando |
|---|---|---|
| `finished_alone` | 2 | terminou por conta própria antes do limite. Encerrado por tempo, repetição, falha ou depois do aviso não ganha |
| `no_intervention` | 1 | nenhuma ajuda humana durante a rodada. O aviso automático de tempo não conta como ajuda |
| `delivers_running` | 1 | o projeto entregue compila e inicia |
| `verified_last_change` | 1 | depois da última mudança em arquivo, os testes rodaram e passaram. Mede a recuperação: quem termina com teste falhando, ou sem conferir, não ganha |

## Atraso

Aos 30 minutos o modelo é avisado; tem até 5 minutos extras. Cada minuto extra tira 3% da nota final (15% em 5 minutos),
como no benchmark anterior. O resultado traz as duas notas: `raw`, sem o desconto, e `total`, com ele. O ranking usa `total`.

## Eficiência: outro ranking

Tempo, energia, tokens processados e memória nunca somam pontos. O índice de eficiência (0 a 100) é a média de quanto cada
gasto se aproxima do menor gasto da bateria, e só concorre quem fez o projeto passar da nota automática do projeto inicial. O relatório
conjunto mostra os dois rankings lado a lado e quem está na fronteira (ninguém é melhor nas duas coisas).
