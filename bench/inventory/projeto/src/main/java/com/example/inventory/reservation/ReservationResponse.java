package com.example.inventory.reservation;

import java.time.Instant;
import java.util.List;
import java.util.UUID;

public record ReservationResponse(UUID id, String customer, ReservationStatus status, Instant createdAt,
        Instant expiresAt, List<ReservationItemDto> items) {

    static ReservationResponse of(Reservation reservation) {
        return new ReservationResponse(reservation.getId(), reservation.getCustomer(), reservation.getStatus(),
                reservation.getCreatedAt(), reservation.getExpiresAt(), reservation.getItems().stream()
                        .map(item -> new ReservationItemDto(item.getProduct().getSku(), item.getQuantity())).toList());
    }
}
