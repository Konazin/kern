package com.example.inventory.stock;

import java.time.Instant;
import java.util.UUID;

public record MovementResponse(MovementType type, int quantity, UUID reservationId, Instant occurredAt) {

    static MovementResponse of(StockMovement movement) {
        return new MovementResponse(movement.getType(), movement.getQuantity(), movement.getReservationId(),
                movement.getOccurredAt());
    }
}
