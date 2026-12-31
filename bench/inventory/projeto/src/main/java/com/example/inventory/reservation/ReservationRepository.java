package com.example.inventory.reservation;

import java.time.Instant;
import java.util.List;
import java.util.UUID;
import org.springframework.data.jpa.repository.JpaRepository;

public interface ReservationRepository extends JpaRepository<Reservation, UUID> {

    List<Reservation> findByCustomerOrderByCreatedAt(String customer);

    List<Reservation> findByStatusAndExpiresAtLessThanEqual(ReservationStatus status, Instant instant);
}
