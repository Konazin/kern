# Regras de negócio

Estas regras foram aprovadas pela operação. Quando o sistema e este documento discordarem, vale o documento.

## Estoque

Para cada produto:

- **Estoque físico** (`onHand`): unidades que estão no depósito.
- **Estoque reservado** (`reserved`): soma das unidades de todas as reservas `PENDING`.
- **Estoque disponível** (`available`): físico menos reservado. É o que ainda pode ser reservado.

O disponível nunca é negativo, e o reservado também não. Unidades só entram por recebimento e só saem por
confirmação de reserva; nenhuma outra operação muda o estoque físico.

## Reservas

Uma reserva é de um cliente e tem um ou mais produtos, cada um com uma quantidade inteira maior que zero. O mesmo
produto não pode aparecer duas vezes na mesma reserva.

A reserva é atendida por inteiro ou recusada por inteiro. Um pedido só é recusado por falta de estoque quando não há
unidades suficientes: haver outros pedidos ao mesmo tempo não é motivo para recusar nem para dar erro.

| Estado | O que significa | Efeito ao entrar no estado |
|---|---|---|
| `PENDING` | aguardando confirmação | as unidades passam a contar como reservadas |
| `CONFIRMED` | venda fechada | as unidades saem do físico e do reservado |
| `CANCELLED` | desistência | as unidades deixam de ser reservadas |
| `EXPIRED` | o prazo acabou | as unidades deixam de ser reservadas |

Só uma reserva `PENDING` muda de estado. `CONFIRMED`, `CANCELLED` e `EXPIRED` são definitivos. Pedidos de mudança ao
mesmo tempo sobre a mesma reserva têm um só vencedor.

Repetir uma confirmação já feita, ou um cancelamento já feito, responde com a reserva como está e não muda mais nada.
Qualquer outra mudança a partir de um estado definitivo é recusada.

## Prazo

Uma reserva vale por 15 minutos (`inventory.reservation.ttl`). A partir do instante `expiresAt` ela não pode mais ser
confirmada, mesmo que a rotina de expiração ainda não tenha passado por ela.

A rotina roda sozinha de tempos em tempos e também pode ser chamada pela API. Cada reserva vencida expira uma vez só.
Uma falha em uma reserva não pode deixar nenhuma delas pela metade.

O tempo da aplicação vem sempre do relógio configurado em `ClockConfiguration`. No ambiente de testes ele é ajustado à
mão.

## Repetição de pedidos

O cliente pode mandar o cabeçalho `Idempotency-Key` ao criar uma reserva. A mesma chave com o mesmo pedido, em
sequência ou ao mesmo tempo, em qualquer instância e mesmo depois de reiniciar, resulta em uma reserva só, e todas as
respostas trazem essa reserva. O pedido é o mesmo quando tem o mesmo cliente e os mesmos produtos e quantidades, em
qualquer ordem.

A mesma chave com um pedido diferente é recusada. Um pedido recusado não ocupa a chave: ela pode ser usada de novo. Sem
a chave, cada pedido é uma reserva nova.

Até a versão atual as chaves repetidas eram aceitas. Por isso há, em produção, reservas legítimas com a mesma chave, e
elas precisam continuar existindo.

## Histórico

Cada mudança de estoque deixa um movimento por produto: `RECEIPT`, `RESERVED`, `CONFIRMED`, `CANCELLED` ou `EXPIRED`,
com a quantidade (sempre positiva) e a reserva, quando houver. Pedidos recusados e repetições não deixam movimento.

## Falhas

Se algo falhar no meio de uma operação, inclusive ao gravar no banco, nada dela pode ficar gravado.
