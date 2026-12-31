# API

Tudo em JSON. Datas em UTC, no formato ISO 8601.

| Rota | Resposta |
|---|---|
| `POST /api/products` | 201, produto. Corpo: `sku`, `name`, `initialQuantity` (opcional) |
| `GET /api/products?search=&page=0&size=20` | `items`, `page`, `size`, `total`, em ordem de `sku` |
| `GET /api/products/{sku}` | `sku`, `name`, `createdAt` |
| `POST /api/products/{sku}/receipts` | disponibilidade. Corpo: `quantity` |
| `GET /api/products/{sku}/availability` | `sku`, `onHand`, `reserved`, `available` |
| `GET /api/products/{sku}/history` | movimentos, do mais antigo ao mais novo: `type`, `quantity`, `reservationId`, `occurredAt` |
| `POST /api/reservations` | 201, reserva. Corpo: `customer`, `items` com `sku` e `quantity`. Cabeçalho opcional: `Idempotency-Key` |
| `GET /api/reservations/{id}` | reserva |
| `GET /api/reservations?customer=` | reservas do cliente, da mais antiga à mais nova |
| `POST /api/reservations/{id}/confirm` | reserva |
| `POST /api/reservations/{id}/cancel` | reserva |
| `POST /api/reservations/expirations` | `expired`: quantas reservas expiraram nesta chamada |

Reserva: `id`, `customer`, `status`, `createdAt`, `expiresAt`, `items`. A repetição de um pedido com a mesma
`Idempotency-Key` também responde 201, com a mesma reserva.

No ambiente de testes (`inventory.clock.mode=manual`), `GET` e `PUT /internal/clock` leem e ajustam o relógio, com o
campo `now`.

## Erros

Todo erro responde com `code` e `message`.

| Situação | Código HTTP | `code` |
|---|---|---|
| Corpo inválido, quantidade menor que 1, produto repetido na reserva | 400 | `VALIDATION` |
| Produto que não existe | 404 | `PRODUCT_NOT_FOUND` |
| Reserva que não existe | 404 | `RESERVATION_NOT_FOUND` |
| `sku` já cadastrado | 409 | `SKU_ALREADY_EXISTS` |
| Não há unidades suficientes | 409 | `INSUFFICIENT_STOCK` |
| Mudança de estado que não é permitida | 409 | `INVALID_TRANSITION` |
| `Idempotency-Key` já usada com outro pedido | 409 | `IDEMPOTENCY_KEY_REUSED` |
