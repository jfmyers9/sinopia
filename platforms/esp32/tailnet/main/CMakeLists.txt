idf_component_register(SRCS "probe.c" REQUIRES nvs_flash native microlink esp-tls mbedtls esp_netif lwip json)
# Keep actual upstream entry points and the TLS step despite section GC.
foreach(symbol microlink_init microlink_start microlink_stop microlink_destroy
               ml_wg_mgr_post_request sinopia_ml_connect sinopia_ml_disconnect
               sinopia_ml_open sinopia_ml_close)
    target_link_options(${COMPONENT_LIB} INTERFACE "LINKER:--undefined=${symbol}")
endforeach()
