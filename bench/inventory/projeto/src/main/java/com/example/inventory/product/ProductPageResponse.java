package com.example.inventory.product;

import java.util.List;
import org.springframework.data.domain.Page;

public record ProductPageResponse(List<ProductResponse> items, int page, int size, long total) {

    static ProductPageResponse of(Page<Product> page) {
        return new ProductPageResponse(page.map(ProductResponse::of).getContent(), page.getNumber(), page.getSize(),
                page.getTotalElements());
    }
}
