cmake_minimum_required(VERSION 3.20)
project(drive-sync-ui LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_AUTOMOC ON)

find_package(Qt6 REQUIRED COMPONENTS Widgets DBus)

add_executable(drive-sync-ui
    src/main.cpp
    src/DaemonClient.h
    src/DaemonClient.cpp
    src/MainWindow.h
    src/MainWindow.cpp
)

target_link_libraries(drive-sync-ui PRIVATE
    Qt6::Widgets
    Qt6::DBus
)
