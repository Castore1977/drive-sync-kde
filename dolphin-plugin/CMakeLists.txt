cmake_minimum_required(VERSION 3.20)
project(dolphin-drive-overlay LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)
set(QT_MAJOR_VERSION 6)
set(BUILD_SHARED_LIBS ON)

find_package(ECM REQUIRED NO_MODULE)
set(CMAKE_MODULE_PATH ${ECM_MODULE_PATH})
include(KDEInstallDirs)
include(KDECMakeSettings)
set(CMAKE_LIBRARY_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/bin")

find_package(Qt6 REQUIRED COMPONENTS Core DBus)
find_package(KF6 REQUIRED COMPONENTS CoreAddons KIO)

kcoreaddons_add_plugin(dolphin-drive-overlay
    SOURCES
        src/DriveOverlayPlugin.h
        src/DriveOverlayPlugin.cpp
    INSTALL_NAMESPACE "kf6/overlayicon"
)

target_link_libraries(dolphin-drive-overlay PRIVATE
    Qt6::Core
    Qt6::DBus
    KF6::CoreAddons
    KF6::KIOCore
)
