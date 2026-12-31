package com.example.inventory.reservation;

import jakarta.validation.constraints.NotBlank;
import jakarta.validation.constraints.NotNull;

public record ReservationItemDto(@NotBlank String sku, @NotNull Integer quantity) {
}
