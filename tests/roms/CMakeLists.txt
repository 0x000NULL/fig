# Fig's own test EXEs (MIT), built with PSn00bSDK v0.24 (scripts/rom-toolchain-pin.txt).
#   cmake -G Ninja -S tests/roms -B <build> -DCMAKE_TOOLCHAIN_FILE=<sdk>/lib/libpsn00b/cmake/sdk.cmake
#   cmake --build <build>
# scripts/build-test-roms.sh / build-test-roms.ps1 (run by the fetch-tests scripts) do this and copy the EXEs to $FIG_TESTS_DIR/fig.

cmake_minimum_required(VERSION 3.21)

project(
	fig-test-roms
	LANGUAGES    C ASM
	VERSION      1.0.0
	DESCRIPTION  "Fig's test EXEs"
)

foreach(rom hello kernel)
	psn00bsdk_add_executable(${rom} GPREL ${rom}/main.c common/fig.c common/bios.s)
	target_include_directories(${rom} PRIVATE common)
endforeach()
