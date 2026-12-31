package com.example.inventory.product;

import static org.assertj.core.api.Assertions.assertThat;
import static org.springframework.test.web.servlet.request.MockMvcRequestBuilders.get;
import static org.springframework.test.web.servlet.result.MockMvcResultMatchers.jsonPath;
import static org.springframework.test.web.servlet.result.MockMvcResultMatchers.status;

import com.example.inventory.support.ApiTest;
import com.fasterxml.jackson.databind.JsonNode;
import org.junit.jupiter.api.Test;

class ProductApiTest extends ApiTest {

    @Test
    void createsAndReadsAProduct() throws Exception {
        String sku = product(7);
        JsonNode found = read("/api/products/" + sku);
        assertThat(found.get("name").asText()).isEqualTo("Test product");
        assertThat(found.get("createdAt").asText()).isEqualTo("2026-03-02T12:00:00Z");
    }

    @Test
    void refusesARepeatedSku() throws Exception {
        String sku = product(1);
        send("/api/products", """
                {"sku": "%s", "name": "Another"}""".formatted(sku))
                .andExpect(status().isConflict())
                .andExpect(jsonPath("$.code").value("SKU_ALREADY_EXISTS"));
    }

    @Test
    void refusesAProductWithoutName() throws Exception {
        send("/api/products", """
                {"sku": "NO-NAME", "name": " "}""")
                .andExpect(status().isBadRequest())
                .andExpect(jsonPath("$.code").value("VALIDATION"));
    }

    @Test
    void searchesByNameOrSku() throws Exception {
        String sku = product(0);
        JsonNode page = read("/api/products?search=" + sku.toLowerCase());
        assertThat(page.get("total").asInt()).isEqualTo(1);
        assertThat(page.at("/items/0/sku").asText()).isEqualTo(sku);
    }

    @Test
    void receivesUnits() throws Exception {
        String sku = product(5);
        send("/api/products/" + sku + "/receipts", """
                {"quantity": 3}""")
                .andExpect(status().isOk())
                .andExpect(jsonPath("$.onHand").value(8))
                .andExpect(jsonPath("$.available").value(8));
        assertThat(read("/api/products/" + sku + "/history").findValuesAsText("quantity")).containsExactly("5", "3");
    }

    @Test
    void saysWhenThereIsNoProduct() throws Exception {
        mvc.perform(get("/api/products/NOTHING/availability"))
                .andExpect(status().isNotFound())
                .andExpect(jsonPath("$.code").value("PRODUCT_NOT_FOUND"));
    }
}
