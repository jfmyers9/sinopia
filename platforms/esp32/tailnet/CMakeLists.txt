cmake_minimum_required(VERSION 3.16)
# Build-only experiment. Never include the upstream sample or its credentials.
if(NOT DEFINED ENV{ML_SOURCE})
    message(FATAL_ERROR "Run verify.py with a pinned ML_SOURCE checkout")
endif()
set(EXTRA_COMPONENT_DIRS "$ENV{ML_SOURCE}/components/microlink" "${CMAKE_CURRENT_LIST_DIR}/native")
set(SDKCONFIG_DEFAULTS "../firmware/sdkconfig.defaults;sdkconfig.defaults")
include($ENV{IDF_PATH}/tools/cmake/project.cmake)
project(sinopia_tailnet_link)
