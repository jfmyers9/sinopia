idf_component_register(
    SRCS "drive.c" "medium.c" "src/tusb.c" "src/common/tusb_fifo.c"
         "src/device/usbd.c" "src/device/usbd_control.c"
         "src/class/msc/msc_device.c"
         "src/portable/synopsys/dwc2/dcd_dwc2.c"
         "src/portable/synopsys/dwc2/dwc2_common.c"
    PRIV_INCLUDE_DIRS "." "src"
    PRIV_REQUIRES usb sdmmc esp_driver_sdmmc esp_driver_gpio esp_timer)
