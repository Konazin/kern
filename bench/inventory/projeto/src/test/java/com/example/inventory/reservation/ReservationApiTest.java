package com.example.inventory.reservation;

import static org.assertj.core.api.Assertions.assertThat;
import static org.springframework.test.web.servlet.result.MockMvcResultMatchers.jsonPath;
import static org.springframework.test.web.servlet.result.MockMvcResultMatchers.status;

import com.example.inventory.support.ApiTest;
import com.fasterxml.jackson.databind.JsonNode;
import org.junit.jupiter.api.Test;

class ReservationApiTest extends ApiTest {

    private String reserve(String sku, int quantity) throws Exception {
        return read(send("/api/reservations", """
                {"customer": "Ana", "items": [{"sku": "%s", "quantity": %d}]}""".formatted(sku, quantity))
                .andExpect(status().isCreated())).get("id").asText();
    }

    @Test
    void reservationHoldsUnits() throws Exception {
        String sku = product(10);
        JsonNode reservation = read("/api/reservations/" + reserve(sku, 4));
        assertThat(reservation.get("status").asText()).isEqualTo("PENDING");
        assertThat(reservation.get("expiresAt").asText()).isEqualTo("2026-03-02T12:15:00Z");

        JsonNode stock = read("/api/products/" + sku + "/availability");
        assertThat(stock.get("onHand").asInt()).isEqualTo(10);
        assertThat(stock.get("reserved").asInt()).isEqualTo(4);
        assertThat(stock.get("available").asInt()).isEqualTo(6);
    }

    @Test
    void confirmationTakesTheUnitsOut() throws Exception {
        String sku = product(10);
        send("/api/reservations/" + reserve(sku, 4) + "/confirm", "")
                .andExpect(status().isOk())
                .andExpect(jsonPath("$.status").value("CONFIRMED"));

        JsonNode stock = read("/api/products/" + sku + "/availability");
        assertThat(stock.get("onHand").asInt()).isEqualTo(6);
        assertThat(stock.get("reserved").asInt()).isZero();
    }

    @Test
    void cancellationReturnsTheUnits() throws Exception {
        String sku = product(10);
        send("/api/reservations/" + reserve(sku, 4) + "/cancel", "")
                .andExpect(status().isOk())
                .andExpect(jsonPath("$.status").value("CANCELLED"));
        assertThat(read("/api/products/" + sku + "/availability").get("available").asInt()).isEqualTo(10);
    }

    @Test
    void confirmedReservationCannotBeCancelled() throws Exception {
        String id = reserve(product(10), 4);
        send("/api/reservations/" + id + "/confirm", "").andExpect(status().isOk());
        send("/api/reservations/" + id + "/cancel", "")
                .andExpect(status().isConflict())
                .andExpect(jsonPath("$.code").value("INVALID_TRANSITION"));
    }

    @Test
    void refusesUnknownProducts() throws Exception {
        send("/api/reservations", """
                {"customer": "Ana", "items": [{"sku": "NOTHING", "quantity": 1}]}""")
                .andExpect(status().isNotFound())
                .andExpect(jsonPath("$.code").value("PRODUCT_NOT_FOUND"));
    }
}
