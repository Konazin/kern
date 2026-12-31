package com.example.inventory.reservation;

import jakarta.validation.Valid;
import jakarta.validation.constraints.NotBlank;
import jakarta.validation.constraints.NotEmpty;
import jakarta.validation.constraints.Size;
import java.util.List;

public record CreateReservationRequest(
        @NotBlank @Size(max = 120) String customer,
        @NotEmpty List<@Valid ReservationItemDto> items) {
}
