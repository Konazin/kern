package com.example.inventory.product;

import java.util.Optional;
import org.springframework.data.domain.Page;
import org.springframework.data.domain.Pageable;
import org.springframework.data.jpa.repository.JpaRepository;
import org.springframework.data.jpa.repository.Query;

public interface ProductRepository extends JpaRepository<Product, Long> {

    Optional<Product> findBySku(String sku);

    boolean existsBySku(String sku);

    @Query("""
            select p from Product p
            where lower(p.name) like lower(concat('%', :text, '%')) or lower(p.sku) like lower(concat('%', :text, '%'))
            """)
    Page<Product> search(String text, Pageable page);
}
